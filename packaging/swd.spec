Name:           swd
Version:        %{swd_version}
Release:        1%{?dist}
Summary:        Shared Linux terminal sessions for the local terminal and browser
License:        Unspecified
URL:            https://github.com/leessmin/swd
Source0:        payload.tar

%description
Run a background Linux terminal session and reconnect from a local
terminal or a browser.

%install
mkdir -p %{buildroot}
tar -xf %{SOURCE0} -C %{buildroot}

%files
%{_bindir}/swd
%doc %{_docdir}/swd
%license %{_licensedir}/swd
