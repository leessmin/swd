const host = document.getElementById('terminal-grid');
const state = document.getElementById('state');
const indicator = document.getElementById('indicator');
const button = document.getElementById('connection-button');
const languageButton = document.getElementById('language-button');
const dimensions = document.getElementById('dimensions');
const token = location.hash.slice(1);
const nerdFont = '"JetBrainsMono Nerd Font Mono"';
const fontSize = 14;
const systemDark = window.matchMedia('(prefers-color-scheme: dark)');

const messages = {
  en: {
    lang: 'en',
    heading: 'Shared terminal',
    note: 'The session keeps running after you close this page.',
    connecting: 'Connecting',
    connected: 'Connected',
    detached: 'Disconnected',
    closed: 'Connection closed',
    failed: 'Connection failed',
    occupied: 'Session in use',
    missingKey: 'Missing access key',
    openFullLink: 'Open the full link printed by swd.',
    connect: 'Connect',
    disconnect: 'Disconnect',
    reconnect: 'Reconnect',
    languageName: 'English',
    switchLanguage: 'Switch to English',
    promptLabel: 'Terminal input',
    tooMuchOutput: 'Too much output to announce. Navigate to rows manually to read it.',
    occupiedPrompt: 'This session is already in use. Take it over and disconnect the current terminal?',
  },
  zh: {
    lang: 'zh-CN',
    heading: '共享终端',
    note: '关闭此页面后，后台会话仍会运行。',
    connecting: '正在连接',
    connected: '已连接',
    detached: '已断开',
    closed: '连接已关闭',
    failed: '连接失败',
    occupied: '会话占用中',
    missingKey: '缺少访问密钥',
    openFullLink: '请打开 swd 输出的完整链接。',
    connect: '连接',
    disconnect: '断开',
    reconnect: '重新连接',
    languageName: '中文',
    switchLanguage: '切换到中文',
    promptLabel: '终端输入',
    tooMuchOutput: '输出过多，无法逐条播报。请手动浏览终端中的各行。',
    occupiedPrompt: '此会话正在使用中。是否抢占并断开当前终端？',
  },
};
const languageKey = 'swd-language';

function preferredLanguage() {
  try {
    const saved = localStorage.getItem(languageKey) ?? localStorage.getItem('web-ssh-language');
    if (saved === 'en' || saved === 'zh') return saved;
  } catch {
    // Browser storage can be disabled.
  }
  return navigator.languages.map((tag) => tag.toLowerCase().split('-')[0])
    .find((code) => code === 'en' || code === 'zh') || 'en';
}

let language = preferredLanguage();
let stateKey = 'connecting';
let actionKey = 'connect';

const darkColors = { foreground: '#dae2f0', cursor: '#7dd3fc' };
const lightColors = {
  foreground: '#222831',
  cursor: '#254daa',
  cursorAccent: '#ffffff',
  selectionBackground: '#cfe1fc',
  black: '#222831',
  red: '#a62938',
  green: '#176637',
  yellow: '#7d560b',
  blue: '#254daa',
  magenta: '#7740a3',
  cyan: '#186670',
  white: '#5a6270',
  brightBlack: '#5b6574',
  brightRed: '#c02a3e',
  brightGreen: '#117438',
  brightYellow: '#856000',
  brightBlue: '#3159be',
  brightMagenta: '#8749ac',
  brightCyan: '#08717b',
  brightWhite: '#626a76',
};

function terminalTheme() {
  const background = getComputedStyle(document.documentElement)
    .getPropertyValue('--terminal-background').trim();
  return { background, ...(systemDark.matches ? darkColors : lightColors) };
}

const terminal = new Terminal({
  cursorBlink: true,
  disableStdin: true,
  fontFamily: nerdFont + ', ui-monospace, monospace',
  fontSize,
  theme: terminalTheme(),
});
systemDark.addEventListener('change', () => {
  terminal.options.theme = terminalTheme();
});
const fit = new FitAddon.FitAddon();
terminal.loadAddon(fit);

let socket;
let resizeFrame;
let controlsSize = false;
const encoder = new TextEncoder();

// A passive browser draws the same output, but the active terminal alone
// answers device queries. Duplicate replies would be read as typed input.
for (const query of [
  { final: 'c' }, { prefix: '>', final: 'c' },
  { final: 'n' }, { prefix: '?', final: 'n' },
  { intermediates: '$', final: 'p' }, { prefix: '?', intermediates: '$', final: 'p' },
]) {
  terminal.parser.registerCsiHandler(query, () => !controlsSize);
}
terminal.parser.registerCsiHandler({ final: 't' }, (params) =>
  !controlsSize && [14, 16, 18, 20, 21].includes(params[0]));
terminal.parser.registerDcsHandler({ intermediates: '$', final: 'q' }, () => !controlsSize);
for (const color of [4, 10, 11, 12]) {
  terminal.parser.registerOscHandler(color, (data) => !controlsSize && data.split(';').includes('?'));
}

function translateState() {
  state.textContent = messages[language][stateKey];
  button.textContent = messages[language][actionKey];
}

function showState(nextState, color, action) {
  stateKey = nextState;
  actionKey = action || 'connect';
  indicator.className = 'status status-' + color;
  button.disabled = !action;
  translateState();
}

function applyLanguage() {
  const message = messages[language];
  const other = messages[language === 'en' ? 'zh' : 'en'];
  document.documentElement.lang = message.lang;
  document.title = 'swd · ' + message.heading;
  document.getElementById('heading').textContent = message.heading;
  document.getElementById('session-note').textContent = message.note;
  languageButton.textContent = other.languageName;
  languageButton.lang = other.lang;
  languageButton.setAttribute('aria-label', other.switchLanguage);
  Terminal.strings.promptLabel = message.promptLabel;
  Terminal.strings.tooMuchOutput = message.tooMuchOutput;
  terminal.textarea?.setAttribute('aria-label', message.promptLabel);
  translateState();
  if (stateKey === 'missingKey') showLinkHint();
}

function showLinkHint() {
  terminal.reset();
  terminal.writeln(messages[language].openFullLink);
}

languageButton.addEventListener('click', () => {
  language = language === 'en' ? 'zh' : 'en';
  try {
    localStorage.setItem(languageKey, language);
  } catch {
    // The language still applies to the current page.
  }
  applyLanguage();
});
applyLanguage();

function viewportSize() {
  const size = fit.proposeDimensions();
  return size ? {
    cols: Math.max(2, Math.min(500, size.cols)),
    rows: Math.max(1, Math.min(300, size.rows)),
  } : { cols: terminal.cols, rows: terminal.rows };
}

function sendSize() {
  const { cols, rows } = viewportSize();
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send('resize ' + cols + ' ' + rows);
  }
}

async function connect() {
  if (!/^[0-9a-f]{64}$/.test(token)) {
    showState('missingKey', 'error');
    showLinkHint();
    return;
  }
  let force = false;
  try {
    const status = await fetch('/status?key=' + encodeURIComponent(token), { cache: 'no-store' });
    if (!status.ok) throw new Error('status unavailable');
    if ((await status.text()) === 'occupied') {
      const prompt = messages[language].occupiedPrompt;
      if (!window.confirm(prompt)) {
        showState('occupied', 'warning', 'reconnect');
        return;
      }
      force = true;
    }
  } catch {
    showState('failed', 'warning', 'reconnect');
    return;
  }
  const { cols, rows } = viewportSize();
  terminal.resize(cols, rows);
  showState('connecting', 'warning');
  const url = new URL('/connect', location.href);
  url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
  url.searchParams.set('cols', cols);
  url.searchParams.set('rows', rows);
  if (force) url.searchParams.set('force', 'true');

  const connection = new WebSocket(url, 'swd.' + token);
  socket = connection;
  let connected = false;
  let detached = false;
  let incoming = Promise.resolve();
  connection.binaryType = 'arraybuffer';
  connection.onopen = () => {
    connected = true;
    terminal.reset();
    terminal.options.disableStdin = false;
    showState('connected', 'success', 'disconnect');
    sendSize();
    terminal.focus();
  };
  connection.onmessage = (event) => {
    if (typeof event.data !== 'string') {
      incoming = incoming.then(async () => {
        const frame = new Uint8Array(event.data);
        if (frame.length >= 4 && frame[0] === 0x53 && frame[1] === 0x57 && frame[2] === 0x44 && frame[3] === 1) {
          const stream = new Blob([frame.subarray(4)]).stream().pipeThrough(new DecompressionStream('deflate'));
          terminal.write(new Uint8Array(await new Response(stream).arrayBuffer()));
        } else {
          terminal.write(frame);
        }
      }).catch(() => connection.close());
      return;
    }
    const layout = /^size (\d+) (\d+) ([01])$/.exec(event.data);
    if (layout) {
      terminal.write('', () => {
        if (socket !== connection) return;
        controlsSize = layout[3] === '1';
        terminal.resize(Number(layout[1]), Number(layout[2]));
        dimensions.textContent = layout[1] + ' × ' + layout[2];
      });
    }
  };
  connection.onclose = () => {
    socket = undefined;
    controlsSize = false;
    terminal.options.disableStdin = true;
    const label = detached ? 'detached' : (connected ? 'closed' : 'failed');
    showState(label, detached ? 'neutral' : 'warning', 'reconnect');
  };
  button.onclick = () => {
    if (socket) {
      detached = true;
      button.disabled = true;
      socket.close();
    } else {
      connect();
    }
  };
}

function sendInput(bytes) {
  if (socket?.readyState === WebSocket.OPEN) {
    for (let offset = 0; offset < bytes.length; offset += 16384) {
      socket.send(bytes.subarray(offset, offset + 16384));
    }
  }
}

terminal.onData((data) => {
  if (controlsSize || (data !== '\x1b[I' && data !== '\x1b[O')) {
    sendInput(encoder.encode(data));
  }
});
terminal.onBinary((data) => sendInput(Uint8Array.from(data, (character) => character.charCodeAt(0))));

function trackVisibleViewport() {
  const viewport = window.visualViewport;
  if (!viewport) return;

  function sync() {
    // Let the browser handle pinch zoom without resizing the shared PTY.
    if (Math.abs(viewport.scale - 1) > 0.01 || viewport.height <= 0) return;
    document.body.style.height = viewport.height + 'px';
    document.body.style.top = viewport.offsetTop + 'px';
  }

  viewport.addEventListener('resize', sync);
  viewport.addEventListener('scroll', sync);
  window.addEventListener('pageshow', sync);
  sync();
}

async function startTerminal() {
  trackVisibleViewport();
  // Measure the terminal grid with the same font used to render the prompt.
  await Promise.allSettled([400, 700].map((weight) =>
    document.fonts.load(weight + ' ' + fontSize + 'px ' + nerdFont)));
  terminal.open(host);
  new ResizeObserver(() => {
    cancelAnimationFrame(resizeFrame);
    resizeFrame = requestAnimationFrame(sendSize);
  }).observe(host);
  connect();
}

startTerminal();
