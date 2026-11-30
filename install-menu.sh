#!/bin/sh
# Register this extracted copy in the current user's application menu.
set -eu
folder=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
dest=${XDG_DATA_HOME:-"$HOME/.local/share"}
name=io.darkproject.KD87AStudio
test -x "$folder/kd87a-studio"
mkdir -p "$dest/applications" "$dest/icons/hicolor/scalable/apps"
install -m 0644 "$folder/assets/$name.svg" "$dest/icons/hicolor/scalable/apps/$name.svg"
# Desktop Entry Exec applies field-code expansion and two levels of escaping.
binary=$(printf '%s' "$folder/kd87a-studio" | sed 's/[\\"$`]/\\&/g;s/\\/\\\\/g;s/%/%%/g')
entry=$(mktemp "$dest/applications/.$name.XXXXXX")
trap 'rm -f -- "$entry"' EXIT
cat > "$entry" <<ENTRY
[Desktop Entry]
Type=Application
Name=KD87A Studio
Comment=Настройка клавиатуры Dark Project и нампада
Exec="$binary"
Icon=$name
Terminal=false
Categories=Settings;HardwareSettings;
StartupWMClass=$name
ENTRY
chmod 0644 "$entry"
mv -- "$entry" "$dest/applications/$name.desktop"
