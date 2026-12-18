// A snapshot ends at the last parsed character or command. If output was split
// mid-sequence, the new display also needs that prefix to parse the live suffix.
#[derive(Default)]
pub struct Tail {
    state: State,
    pending: Vec<u8>,
}

#[derive(Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Csi,
    String {
        osc: bool,
    },
    Utf8(u8),
}

impl Tail {
    pub fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.advance(byte);
        }
    }

    pub fn pending(&self) -> &[u8] {
        &self.pending
    }

    fn advance(&mut self, byte: u8) {
        match self.state {
            State::Ground => self.start(byte),
            State::Escape => match byte {
                b'[' if self.pending.len() == 1 => self.extend(byte, State::Csi),
                b']' | b'P' | b'X' | b'^' | b'_' if self.pending.len() == 1 => {
                    self.state = State::String { osc: byte == b']' };
                    // Ignore the tail of a partial OSC/DCS on a new display without
                    // reissuing side effects or showing its payload as text.
                    self.pending
                        .extend_from_slice(if byte == b']' { b"]999;" } else { b"_" });
                }
                0x20..=0x2f => self.extend(byte, State::Escape),
                0x1b => self.start(byte),
                0x30..=0x7e | 0x18 | 0x1a => self.clear(),
                _ => {}
            },
            State::Csi => match byte {
                0x20..=0x3f => self.extend(byte, State::Csi),
                0x1b => self.start(byte),
                0x40..=0x7e | 0x18 | 0x1a => self.clear(),
                _ => {}
            },
            State::String { osc } => match byte {
                0x07 if osc => self.clear(),
                0x18 | 0x1a => self.clear(),
                0x1b => self.start(byte),
                _ => {}
            },
            State::Utf8(remaining) => match byte {
                0x80..=0xbf if remaining > 1 => self.extend(byte, State::Utf8(remaining - 1)),
                0x80..=0xbf => self.clear(),
                _ => self.start(byte),
            },
        }
    }

    fn start(&mut self, byte: u8) {
        self.clear();
        match byte {
            0x1b => self.extend(byte, State::Escape),
            0xc2..=0xdf => self.extend(byte, State::Utf8(1)),
            0xe0..=0xef => self.extend(byte, State::Utf8(2)),
            0xf0..=0xf4 => self.extend(byte, State::Utf8(3)),
            _ => {}
        }
    }

    fn extend(&mut self, byte: u8, state: State) {
        if self.pending.len() < 128 {
            self.pending.push(byte);
        }
        self.state = state;
    }

    fn clear(&mut self) {
        self.pending.clear();
        self.state = State::Ground;
    }
}

#[cfg(test)]
mod tests {
    use super::Tail;

    #[test]
    fn retains_partial_sequences_at_attachment_boundaries() {
        let mut tail = Tail::default();
        tail.push(b"before\x1b[38;2;1;");
        assert_eq!(tail.pending(), b"\x1b[38;2;1;");
        tail.push(b"2;3m\xe4\xbd");
        assert_eq!(tail.pending(), b"\xe4\xbd");
        tail.push(b"\xa0");
        assert!(tail.pending().is_empty());
        tail.push(b"\x1b]52;c;partial");
        assert_eq!(tail.pending(), b"\x1b]999;");
        tail.push(b"\x1b\\");
        assert!(tail.pending().is_empty());
    }
}
