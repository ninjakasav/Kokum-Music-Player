# Packs what scripts/build.sh has built; run that instead of rpmbuild.
Name: kokum
Version: %{kokum_version}
Release: 1
Summary: Music player for local folders, Navidrome, Subsonic and Jellyfin
License: GPL-3.0-only
URL: https://github.com/ninjakasav/Kokum-Music-Player

# Loaded while it runs, so rpm doesn't find these by itself. The names of the files are the same on
# all distributions; those of the packages aren't.
Requires: libEGL.so.1()(64bit)
Requires: libX11.so.6()(64bit)
Requires: libX11-xcb.so.1()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libwayland-egl.so.1()(64bit)
Requires: libxkbcommon.so.0()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: hicolor-icon-theme
Recommends: xdg-desktop-portal

# Already stripped.
%global debug_package %{nil}
%global __strip /bin/true
%global _build_id_links none

%description
Kokum is a light, fast desktop music player. It shows local folders, network
folders and music servers as one library, plays without gaps, and has internet
radio, a mini player and a visualizer.

%install
DESTDIR=%{buildroot} PREFIX=/usr %{kokum_files}/install.sh

%files
/usr/bin/kokum
/usr/share/applications/kokum.desktop
/usr/share/icons/hicolor/scalable/apps/kokum.svg
%dir /usr/share/licenses/kokum
%license /usr/share/licenses/kokum/LICENSE
%license /usr/share/licenses/kokum/THIRD-PARTY-LICENSES.txt
