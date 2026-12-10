# This process owns the guest playback sink. Its output is raw stereo S16LE at 48 kHz.
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
command -v pw-record >/dev/null && command -v wpctl >/dev/null || exit 69

exec 4>"$XDG_RUNTIME_DIR/deskvm-mac-speakers.lock" || exit 69
flock -n 4 || exit 75

previous=$(wpctl inspect @DEFAULT_AUDIO_SINK@ 2>/dev/null)
old_id=$(printf '%s\n' "$previous" | sed -n '1s/^id \([0-9]*\),.*/\1/p')
old_driver=$(printf '%s\n' "$previous" | sed -n 's/^[ *]*alsa.driver_name = "\([^"]*\)".*/\1/p')
old_name=$(printf '%s\n' "$previous" | sed -n 's/^[ *]*node.name = "\([^"]*\)".*/\1/p')
rec=""
guard=""
sink_id=""
selected=no

default_id() {
    wpctl inspect @DEFAULT_AUDIO_SINK@ 2>/dev/null | sed -n '1s/^id \([0-9]*\),.*/\1/p'
}

cleanup() {
    if [ "$selected" = yes ] && [ -n "$old_id" ] && [ "$(default_id)" = "$sink_id" ]; then
        wpctl set-default "$old_id" >/dev/null 2>&1 || :
    fi
    [ -z "$rec" ] || kill "$rec" 2>/dev/null || :
    [ -z "$guard" ] || kill "$guard" 2>/dev/null || :
}
trap cleanup EXIT
trap 'exit 0' HUP INT TERM

# Close the sink when the host closes stdin, even if no guest app is playing.
exec 3<&0
pw-record --raw --target 0 --rate 48000 --channels 2 --channel-map stereo --format s16 --latency 20ms \
    -P '{"media.class":"Audio/Sink","node.name":"deskvm-mac-speakers","node.description":"Mac Speakers","priority.session":900}' - &
rec=$!
(while IFS= read -r line <&3; do :; done; kill -TERM "$$" 2>/dev/null) &
guard=$!
for attempt in 1 2 3 4 5 6 7 8 9 10; do
    sink_id=$(LC_ALL=C wpctl status -n 2>/dev/null |
        sed -n 's/^[^0-9]*\([0-9][0-9]*\)\. deskvm-mac-speakers .*/\1/p')
    [ -z "$sink_id" ] || break
    kill -0 "$rec" 2>/dev/null || exit 69
    sleep .2
done
[ -n "$sink_id" ] || exit 69
case "$old_driver:$old_name" in
    virtio_snd:*|virtio-snd:*|*:auto_null|*:dummy|:)
        if wpctl set-default "$sink_id" >/dev/null 2>&1; then selected=yes; fi
        ;;
esac
printf 'DeskVM Mac Speakers ready\n' >&2
wait "$rec"
