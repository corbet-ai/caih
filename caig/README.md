# caig: a text spoken aloud

`caig-order` is how [`cai job`](https://git.corbet.ch/corbet-ai/cai) has a text spoken. It starts `caig speak`, a command
of [`caig`](https://git.corbet.ch/corbet-ai/caig) that asks the speech models of the Gemini API; card:
`cards/caig-order.toml`.

Such a model speaks every word it is given, a stage direction as well. So the brief of the order is the text and nothing
else, and all the rest stands in `order.json`, which `cai job` leaves beside it:

| Field | Becomes |
|---|---|
| `brief` | the text, word for word |
| `want.voice` | who speaks, by a name in `caig voices`; without it `kore` does, and a note says so |
| `want.speakers` | in its place for a talk between two: `{"Anna": "kore", "Ben": "puck"}`, and every turn of the text begins with `Anna:` or `Ben:` |
| `want.manner` | how it should sound, in a few words |
| `want.language` | the language, such as `de-CH`; without it the model finds out by itself |
| `want.media_types` | the form: `audio/wav` as it comes, or `audio/flac`, `audio/mpeg`, `audio/ogg` made of it here; of several the first that there is |

The sound is `files/speech.<form>`. When it is as long as the models can speak in one go, a note says that sentences may
be missing; the provider itself calls it complete.

`CAIG` names the program where it is not on `PATH`; `jq` and `ffmpeg` have to be there.

Settings for the [cage](../cage/README.md), `~/.config/caih/cage/caig-order.sh`:

    CAIG=/opt/caig/caig GEMINI_API_KEY=$(cat /run/keys/gemini)
    pass=(CAIG GEMINI_API_KEY)

A key of a project without a payment method can cost nothing: when its free calls are used up, the provider says no and
when to come back, and `cai` leaves that model alone until then.
