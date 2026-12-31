# cstt: recordings to text

`cstt-order` is how [`cai job`](https://git.corbet.ch/corbet-ai/cai) has a recording written down on this machine. It
starts `cstt`, a program of [`cair`](https://git.corbet.ch/corbet-ai/cair) that runs a speech model on the graphics
card or the processor; card: `cards/cstt-order.toml`.

A speech model takes no instructions, so there is no brief to read. What it has to know stands in `order.json`, which
`cai job` leaves beside the brief:

| Field | Becomes |
|---|---|
| `inputs[0].path` | the recording, exactly one |
| `inputs[0].language` | `--language`; without it the model guesses |
| `want.media_types` | the form: `text/plain`, `text/vtt` (subtitles) or `application/json` (each word with its time); of several the first that there is. No `want`: text |

The transcript goes to standard output. `CSTT` names the program where it is not on `PATH`, `CSTT_CACHE` the folder of
its models; nothing is fetched. `jq` and `ffmpeg` have to be there.

Settings for the [cage](../cage/README.md), `~/.config/caih/cage/cstt-order.sh`. The recording comes from anywhere and is
taken apart by `ffmpeg`, and nothing of this needs a network:

    CSTT_CACHE=/srv/models/speech
    pass=(CSTT_CACHE)
    see=("$CSTT_CACHE" /sys/dev/char /sys/devices)   # the models, and what the driver reads about the card
    for p in /dev/dri/renderD*; do [ ! -c "$p" ] || dev+=("$p"); done
    only=1
