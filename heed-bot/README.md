# heed-bot

Heed's meeting bot. It joins a Google Meet, Zoom or Teams call as a guest in
Chromium, driven over the Chrome DevTools Protocol, and streams the call's
audio out as 16 kHz mono PCM, with who is speaking when the call shows it.

One core, two ways to run it:

- **On the user's Mac.** Heed links this crate and runs the bot in a headless
  Chrome, Chromium, Edge or Brave that is already installed. Nothing is
  downloaded. The audio becomes the meeting's recording in Heed.
- **On a server.** `heed-bot-server` answers the part of Vexa's API that Heed
  uses, so Heed's "My server" mode (or any Vexa client) works against it.

## How it works

- `src/agent.js` is injected into the meeting page before the page's own
  scripts. It wraps `RTCPeerConnection` to collect every remote audio track,
  mixes them in an `AudioContext`, and an `AudioWorklet` cuts the mix into
  100 ms PCM16 frames that reach Rust through a CDP binding
  (`Runtime.addBinding`). It answers the page's camera request with a branded
  tile (the Heed mark, "Taking notes") and its microphone request with silence.
  It also watches the active-speaker indicator and the chat.
- `src/platforms.rs` holds the selectors for each platform, one table each.
  When a platform changes its UI, that is the file to update.
- `src/lifecycle.rs` is the bot's state machine: joining, waiting_room,
  active, then ended or failed with a reason (not admitted, removed, meeting
  ended, alone for two minutes, "stop notes" typed in the chat).
- `src/bot.rs` drives the browser: each second it looks at the page, does
  what the page asks next, and feeds what it sees to the state machine.

Once let in, the bot posts one message in the chat saying whose notetaker it
is, and that typing `stop notes` or removing it stops it. It then does exactly
that.

## Running the server

```sh
cp .env.example .env     # set HEED_BOT_API_KEY and the transcription endpoint
docker compose up -d --build
curl -H "X-API-Key: $KEY" http://127.0.0.1:8056/bots/status
```

Then in Heed: Meetings → bot settings → **My server**, with the server's
HTTPS address and the key, and **Test connection**.

Without Docker: `cargo run --release --features server --bin heed-bot-server`,
with Chromium installed and the same environment variables.

### API

The same paths, header and shapes as Vexa's:

| Method   | Path                           | Does                                                                                             |
| -------- | ------------------------------ | ------------------------------------------------------------------------------------------------ |
| `POST`   | `/bots`                        | Sends a bot: `{meeting_url}` or `{platform, native_meeting_id}`, optional `bot_name`, `passcode` |
| `GET`    | `/transcripts/{platform}/{id}` | Status and segments `{speaker, text, start, end, completed}`                                     |
| `DELETE` | `/bots/{platform}/{id}`        | Makes the bot leave                                                                              |
| `GET`    | `/bots/status`                 | Running bots                                                                                     |
| `GET`    | `/health`                      | `ok`, without a key                                                                              |

Statuses: `requested`, `joining`, `awaiting_admission`, `active`, `stopping`
(left, last chunks transcribing), `completed`, `failed`, with a `reason`.

### Environment

| Variable                    | Default                     |                                                        |
| --------------------------- | --------------------------- | ------------------------------------------------------ |
| `HEED_BOT_API_KEY`          | required (24+ chars)        | Clients send it as `X-API-Key`                         |
| `TRANSCRIBE_URL`            | `https://api.openai.com/v1` | Any OpenAI-compatible `/audio/transcriptions`          |
| `TRANSCRIBE_API_KEY`        |                             | Bearer token for it                                    |
| `TRANSCRIBE_MODEL`          | `whisper-1`                 |                                                        |
| `TRANSCRIBE_LANGUAGE`       | detect                      |                                                        |
| `CHUNK_SECONDS`             | `15`                        | Audio per request, cut at a pause                      |
| `HEED_BOT_MAX_CONCURRENT`   | `4`                         | More bots get `429`                                    |
| `KEEP_AUDIO`                | `false`                     | Keep each call as `data/audio/meeting-<id>.wav`        |
| `HEED_BOT_NAME`             | `Heed Notetaker`            | When the client sends no name                          |
| `HEED_BOT_DISCLOSURE`       | `true`                      | The chat introduction                                  |
| `HEED_BOT_DATA`             | `data` (`/data` in Docker)  | SQLite database and kept audio                         |
| `HEED_BOT_BIND`             | `0.0.0.0:8056`              |                                                        |
| `HEED_BOT_BROWSER`          | found on `PATH`             | Chromium executable                                    |
| `HEED_BOT_NO_SANDBOX`       | `false` (`1` in Docker)     | Chromium without its sandbox                           |
| `HEED_BOT_SHUTDOWN_SECONDS` | `90`                        | How long a stop waits for bots to leave                |
| `HEED_BOT_DEBUG_DIR`        | off                         | Saves a screenshot and page text at each status change |

On `SIGTERM` the server stops taking bots, every bot leaves its call, and the
last chunks are transcribed before it exits.

Transcription is pluggable through that one endpoint: OpenAI, Groq, or a
self-hosted Whisper server with the OpenAI API (such as speaches) next to this
container. Only text is stored; audio is kept only with `KEEP_AUDIO=true`.

### Security

- The API key is the only thing between the internet and bots joining calls
  in your name. Keep it secret, make it long (`openssl rand -hex 32`), and
  rotate it if it leaks.
- Serve the API over HTTPS only. The compose file binds to `127.0.0.1`; put a
  TLS reverse proxy (Caddy, nginx, a tunnel) in front of it.
- Chromium runs without its own sandbox in the container. Run the container
  unprivileged (as shipped: non-root user, no extra capabilities) and keep it
  on a host that does nothing else sensitive.
- Transcripts are meeting content. The SQLite database is in the `/data`
  volume; back it up and delete it like any other meeting records.

## Tests

```sh
cargo test                       # link parsing, state machine, PCM framing, chunking
cargo test --features server     # plus the server's store, API parsing, transcription replies
# A real browser: plays a tone into a page and checks it comes back through the binding.
cargo test --test browser -- --ignored --nocapture
# Join a real meeting (someone has to let the bot in):
HEED_BOT_TEST_MEETING=https://meet.google.com/abc-defg-hij HEED_BOT_HEADFUL=1 \
  cargo test --test browser joins_a_meeting -- --ignored --nocapture
```

Set `HEED_BOT_BROWSER` if Chrome isn't found.

## Limits

- Platforms change their web clients; selectors in `src/platforms.rs` will
  need updates. `HEED_BOT_DEBUG_DIR` shows what the bot saw.
- Some Google Workspace meetings only admit signed-in users from the
  organisation; the bot fails with `guests_blocked`.
- Zoom's web client must be enabled for the meeting, and some Zoom accounts
  require signed-in participants.
- Recording people needs their consent where you are, and the platforms'
  terms limit automated participants. The chat introduction and "stop notes"
  help with the first; check the second for your use.
