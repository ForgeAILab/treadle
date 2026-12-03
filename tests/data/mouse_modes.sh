#!/bin/sh
# Run in a shell tab: sh tests/data/mouse_modes.sh
mode=${1:-1003}
printf 'scrollback before mouse program\r\n'
printf '\033[?1049h\033[?%sh\033[?1006h\033[?1007h\033[?1004h\033[?2004h\033[>31uREADY' "$mode"
if [ "${2:-exit}" = hold ]; then
    printf '\r\nPress q to exit the mouse-mode fixture.\r\n'
    stty -echo -icanon
    while byte=$(dd bs=1 count=1 2>/dev/null); do
        [ "$byte" = q ] && break
    done
elif [ "${2:-exit}" = wait ]; then
    stty -echo -icanon
    dd bs=1 count=1 >/dev/null 2>/dev/null
fi
