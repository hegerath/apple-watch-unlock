Name:           apple-watch-unlock
Version:        0.3.1
Release:        1%{?dist}
Summary:        Unlock your own GNOME session with a nearby Apple Watch

# All dual-licensed Rust dependencies are used under MIT.
License:        MIT
URL:            https://github.com/hegerath/apple-watch-unlock
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.gz

BuildRequires:  cargo
BuildRequires:  cargo-rpm-macros
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  dbus-daemon
BuildRequires:  gjs
BuildRequires:  systemd-rpm-macros
BuildRequires:  /usr/bin/hardlink
Requires:       bluez
Requires:       systemd
Obsoletes:      watch-unlock-linux < %{version}-%{release}
Provides:       watch-unlock-linux = %{version}-%{release}
%{?systemd_requires}

%description
A Rust daemon that recognizes nearby Apple Watch Bluetooth LE advertisements
and unlocks only the current user's active graphical session. GNOME screen-on
and system-resume signals refresh discovery in addition to continuous scanning.
The daemon runs as an opt-in user service, without root privileges.
Each user must configure their own private Watch IRK before enabling
the service.
Passive advertisement recognition is not Apple's challenge-response protocol.

%prep
%autosetup -n %{name}-%{version} -a 1
%cargo_prep -v vendor

%build
export CARGO_HOME=.cargo
export RUSTFLAGS="%{build_rustflags}"
cargo build --profile rpm --frozen --offline -j %{_smp_build_ncpus}
%cargo_vendor_manifest
mkdir bundled-licenses
find vendor -type f \( -iname 'LICENSE*' -o -iname 'COPYING*' -o -iname 'NOTICE*' \) \
    -exec cp --parents -t bundled-licenses {} +
hardlink --content bundled-licenses

%install
install -Dpm 0755 target/release/%{name} %{buildroot}%{_libexecdir}/%{name}
install -Dpm 0644 apple-watch-unlock.service \
    %{buildroot}%{_userunitdir}/apple-watch-unlock.service
install -d %{buildroot}%{_datadir}/gnome-shell/extensions/apple-watch-unlock@watch-unlock-linux
install -pm 0644 gnome-extension/apple-watch-unlock@watch-unlock-linux/{metadata.json,extension.js,bridge.js,prompt-state.js,authorization.js} \
    %{buildroot}%{_datadir}/gnome-shell/extensions/apple-watch-unlock@watch-unlock-linux/
install -d %{buildroot}%{_defaultlicensedir}/%{name}
cp -a bundled-licenses %{buildroot}%{_defaultlicensedir}/%{name}/

%check
export CARGO_HOME=.cargo
export RUSTFLAGS="%{build_rustflags}"
cargo test --profile rpm --frozen --offline -j %{_smp_build_ncpus}
gjs -m tests/prompt-state.js
gjs -m tests/authorization.js
GIO_USE_VFS=local dbus-run-session -- gjs -m tests/authorization-dbus.js

# Deliberately omit systemd_user_post: installation must not apply enable presets.
%preun
%systemd_user_preun apple-watch-unlock.service

%postun
%systemd_user_postun_with_restart apple-watch-unlock.service

%files
%license LICENSE cargo-vendor.txt
%license %{_defaultlicensedir}/%{name}/bundled-licenses
%doc README.md apple-watch-unlock.cfg
%{_libexecdir}/%{name}
%{_userunitdir}/apple-watch-unlock.service
%{_datadir}/gnome-shell/extensions/apple-watch-unlock@watch-unlock-linux/

%changelog
* Tue Dec 29 2026 apple-watch-unlock contributors - 0.3.1-1
- Release version 0.3.1.

* Tue Dec 29 2026 apple-watch-unlock contributors - 0.3.0-1
- Release version 0.3.0.

* Tue Dec 29 2026 apple-watch-unlock contributors - 0.2.0-2
- Require the visible GNOME password prompt for Watch unlocking.
- Package the opt-in GNOME Shell 51 extension.

* Tue Dec 29 2026 apple-watch-unlock contributors - 0.2.0-1
- Release configurable startup settings and the renamed user-service package.

* Tue Dec 29 2026 apple-watch-unlock contributors - 0.1.0-2
- Rename the project and package to apple-watch-unlock.
- Load the IRK and configurable RSSI/timing settings once at startup.
- Ship an example user configuration in the documentation directory.

* Tue Dec 29 2026 apple-watch-unlock contributors - 0.1.0-1
- Refresh BLE discovery on GNOME screen activation and system resume.
