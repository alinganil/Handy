<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/banner-light.png">
  <img alt="Heed: dictation and meeting notes for your Mac, on-device by default" src="docs/assets/banner-light.png" width="100%">
</picture>

<p><strong>Press a shortcut, speak, and Heed types it into whatever app you're in. It also records meetings and writes the notes. Speech is turned into text on your Mac.</strong></p>

<p>
  <a href="https://github.com/alinganil/Handy/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/alinganil/Handy?filter=heed-*&label=release&color=4442b0"></a>
  <img alt="Platform: macOS on Apple Silicon" src="https://img.shields.io/badge/macOS-Apple%20Silicon-15141c?logo=apple&logoColor=white">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-e04a2f"></a>
</p>

<p>
  <a href="https://github.com/alinganil/Handy/releases/latest/download/Heed.dmg"><img alt="Download Heed for macOS" src="https://img.shields.io/badge/Download%20for%20macOS-Apple%20Silicon-4442b0?style=for-the-badge&logo=apple&logoColor=white" height="44"></a>
</p>

<sub>Apple Silicon only. The app isn't notarized yet, so open it the first time with right-click → Open. See <a href="#install">Install</a>.</sub>

</div>

---

## Contents

- [What it does](#what-it-does)
- [Privacy](#privacy)
- [Install](#install)
- [Quick start](#quick-start)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Models](#models)
- [Connect AI agents (MCP)](#connect-ai-agents-mcp)
- [Build from source](#build-from-source)
- [Troubleshooting](#troubleshooting)
- [Credits](#credits)

## What it does

### Dictate in any app

Hold <kbd>⌥ Option</kbd> + <kbd>Space</kbd> and talk, then let go. Heed transcribes on your Mac and pastes the text where your cursor is. Tap the shortcut instead of holding it to keep recording hands-free until you press it again. A small pill at the bottom of the screen shows that Heed is listening. Press <kbd>Esc</kbd> to cancel.

<img src="docs/assets/dictation.png" alt="The Heed recording pill under an email being dictated" width="100%">

The Home page shows your recent dictations, how many words you've dictated, and the apps you dictate into most.

<img src="docs/assets/home.png" alt="Heed's Home page with recent dictations, weekly stats and where you dictate" width="100%">

### Spells names your way

Add names, products and jargon to the **Dictionary**, or import a list. Heed uses these words when it transcribes, when it cleans up text, and in meeting notes. After a meeting, Heed suggests words it heard so you can add them in one click.

<img src="docs/assets/dictionary.png" alt="The Dictionary page with custom words" width="100%">

**Coming in the next release: learning from your corrections.** After Heed pastes a dictation, it watches that text field for a moment. If you fix a name it got wrong, Heed adds your spelling to the Dictionary and uses it from then on. This also runs entirely on your Mac.

### Never loses a dictation

- **Waits for a text field.** If nothing that takes text has focus when you finish, Heed holds the dictation and pastes it as soon as you click into a text field. If you don't click into one within 60 seconds, it copies the text to the clipboard instead. Press <kbd>Esc</kbd> to drop it.
- **Paste the last transcript again.** Press <kbd>⌃ Control</kbd> + <kbd>⌘ Command</kbd> + <kbd>V</kbd> to paste your most recent dictation into the focused app.
- **History** keeps your past dictations, so you can copy one back out later.

### Meeting notes

Start a meeting from Home or the Meetings page. Heed records your microphone and, on macOS 14.2 or later, what your Mac plays, so the other people on a call are included even when you wear headphones. When the meeting ends, Heed transcribes it on your Mac. Your AI provider then writes a summary, decisions, key points and tasks.

- **Tasks** from every meeting are collected on one page, with owners when someone was named.
- **Vexa bot (optional).** For Zoom, Google Meet or Microsoft Teams, Heed can send a [Vexa](https://vexa.ai) bot to join the call. Vexa transcribes it with speaker names, and Heed collects the transcript. You can use Vexa's hosted service or run your own server. The bot sends the call to whichever Vexa server you choose, so it's opt-in.

<img src="docs/assets/meeting-notes.png" alt="A meeting's notes in Heed: summary, decisions and key points" width="100%">

### Snippets, styles and voice edits

- **Snippets.** Save text you type often, like a calendar link, an address or a sign-off, and give it a trigger phrase. Say the trigger, on its own or mid-sentence, and Heed types the saved text exactly.
- **Style.** Choose how formal to sound in personal chats, work chat, email and everything else: Formal, Casual, Very casual, or your own description. Heed matches the style of the app you're dictating into, and code editors always keep your words exactly as spoken. With AI cleanup on, Heed rewrites to match. Without it, Heed applies only simple rules, such as dropping the final period.
- **Transforms** (off by default, needs an AI provider). Select text in any app, hold <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>E</kbd> and say what to change, such as "make this friendlier" or "turn this into a list". With nothing selected, Heed writes what you ask for. Saved transforms run on their own keys. Two come built in: Polish on <kbd>⌥</kbd> <kbd>1</kbd> and Prompt engineer on <kbd>⌥</kbd> <kbd>2</kbd>.

<table>
  <tr>
    <td width="50%"><img src="docs/assets/snippets.png" alt="The Snippets page"></td>
    <td width="50%"><img src="docs/assets/style.png" alt="The Style page with Formal, Casual and Very casual presets"></td>
  </tr>
</table>

### Online models with your own key

Local models are the default. If you'd rather use a hosted speech model, add your own API key for OpenAI, Groq, Deepgram or ElevenLabs, or point Heed at any server that offers an OpenAI-compatible `/audio/transcriptions` endpoint. Keys are stored in the macOS Keychain. Before audio goes to a provider for the first time, Heed asks you to confirm. Meetings can keep using a local model even when dictation uses an online one.

<img src="docs/assets/online-models.png" alt="The Online tab on the Models page with OpenAI connected" width="100%">

## Privacy

Heed works on-device by default. Speech is turned into text on your Mac, and audio, transcripts and meeting notes are stored on your Mac.

Data leaves your Mac only if you turn on a feature that uses an outside service:

| You choose                                    | What's sent                        | Where it goes                               |
| --------------------------------------------- | ---------------------------------- | ------------------------------------------- |
| An online speech model                        | Audio of that dictation or meeting | That provider, using your API key           |
| Cloud AI cleanup, meeting notes or transforms | Text, never audio                  | The AI provider you set up, using your key  |
| A Vexa meeting bot                            | The call the bot joins             | The Vexa server you set: hosted or your own |

Apple Intelligence can do the cleanup, notes and transforms on your Mac. Model files are downloaded from Hugging Face when you choose them.

## Install

1. Download [`Heed.dmg`](https://github.com/alinganil/Handy/releases/latest/download/Heed.dmg). It runs on Apple Silicon Macs only (M1 or later).
2. Open the DMG and drag **Heed** into **Applications**.
3. The first time, **right-click Heed → Open**, then click **Open**. This is needed once because the app isn't notarized yet. If macOS still blocks it, go to **System Settings → Privacy & Security** and click **Open Anyway**.
4. Grant the permissions Heed asks for:
   - **Microphone**, so Heed can hear you.
   - **Accessibility**, so your shortcut works in every app and Heed can paste where your cursor is.
   - **Screen & System Audio Recording** (optional, macOS 14.2 or later), so meetings include the other people on a call. Without it, Heed records only your microphone.

## Quick start

1. Open Heed and pick a model when asked. **Parakeet Unified English 0.6B** is recommended for English. For other languages, the Models page recommends one.
2. Click into any text field, such as a note or a message.
3. Hold <kbd>⌥ Option</kbd> + <kbd>Space</kbd>, say a sentence, and let go. The text appears where your cursor is.
4. Optional: add a few names to the **Dictionary**, or start a meeting from **Home**.

You can change any shortcut in **Settings → General**.

## Keyboard shortcuts

These are the macOS defaults. You can change any of them in Settings.

| Action                                     | Default shortcut                                      |
| ------------------------------------------ | ----------------------------------------------------- |
| Dictate (hold to talk, or tap to toggle)   | <kbd>⌥</kbd> <kbd>Space</kbd>                         |
| Dictate with AI cleanup                    | <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>Space</kbd>            |
| Cancel recording                           | <kbd>Esc</kbd>                                        |
| Paste last transcript                      | <kbd>⌃</kbd> <kbd>⌘</kbd> <kbd>V</kbd>                |
| Edit with voice (transforms on)            | <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>E</kbd>                |
| Show last transform change (transforms on) | <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>Z</kbd>                |
| Polish / Prompt engineer (transforms on)   | <kbd>⌥</kbd> <kbd>1</kbd> / <kbd>⌥</kbd> <kbd>2</kbd> |
| Search                                     | <kbd>⌘</kbd> <kbd>K</kbd>                             |

Shortcuts that use the `fn` (Globe) key work only on Apple keyboards. A third-party keyboard doesn't send `fn` to macOS.

## Models

**On your Mac.** Heed runs speech models with [transcribe-cpp](https://crates.io/crates/transcribe-cpp) and uses Metal on Apple Silicon. The Models page recommends models for the languages you speak, including:

| Model                         | Good for                                      |
| ----------------------------- | --------------------------------------------- |
| Parakeet Unified English 0.6B | English dictation (recommended)               |
| Nemotron Streaming 3.5        | Many European languages                       |
| Canary 180M Flash             | Small and fast on any Mac                     |
| Cohere Transcribe             | Many languages, strongest in Greek and Polish |
| Whisper Medium                | The widest language coverage, but slower      |

More are on the Models page, including Parakeet, Qwen3-ASR, Voxtral, Granite, SenseVoice and the other Whisper sizes.

**Online, with your key.**

| Provider        | Models                                               |
| --------------- | ---------------------------------------------------- |
| OpenAI          | GPT-4o Transcribe, GPT-4o mini Transcribe, Whisper   |
| Groq            | Whisper Large v3 Turbo, Whisper Large v3             |
| Deepgram        | Nova-3                                               |
| ElevenLabs      | Scribe v1                                            |
| Custom endpoint | Any OpenAI-compatible `/audio/transcriptions` server |

**AI cleanup, notes and transforms** use the provider you set under **Post Process**: Apple Intelligence (on-device), OpenAI, Anthropic, OpenRouter, Groq, Cerebras, Z.AI, AWS Bedrock, or any OpenAI-compatible server.

## Connect AI agents (MCP)

Heed can give AI agents such as Claude Code, Claude Desktop, Cursor and other [MCP](https://modelcontextprotocol.io) clients access to your meetings, transcripts, tasks and dictation history over Streamable HTTP. It's off by default.

**Turn it on** in Settings → Advanced → MCP Server. Heed creates an access token the first time and listens on `http://127.0.0.1:47180/mcp`. You can change the port. Every request must include `Authorization: Bearer <token>`.

**Connect Claude Code.** The settings page has a copy button with your token filled in.

```bash
claude mcp add --transport http heed http://127.0.0.1:47180/mcp --header "Authorization: Bearer <token>"
```

Other clients take the same URL and header in their JSON config:

```json
{
  "mcpServers": {
    "heed": {
      "type": "http",
      "url": "http://127.0.0.1:47180/mcp",
      "headers": { "Authorization": "Bearer <token>" }
    }
  }
}
```

Tools: `list_meetings`, `get_meeting`, `search`, `list_tasks` and `get_dictation_stats` only read your data. `add_task` and `complete_task` change tasks and nothing else.

**From another device:** turn on _Allow other devices_, then connect to this Mac's address. Anyone who can reach the port and has the token can read your meetings. Use a private network such as [Tailscale](https://tailscale.com), and don't expose the port to the internet. The server speaks plain HTTP. If the token leaks, regenerate it.

## Build from source

You'll need [Rust](https://rustup.rs/) (latest stable), [Bun](https://bun.sh/), [CMake](https://cmake.org/) (`brew install cmake`) and the Xcode Command Line Tools (`xcode-select --install`).

```bash
git clone git@github.com:alinganil/Handy.git
cd Handy
bun install

# The voice activity detection model the app needs
mkdir -p src-tauri/resources/models
curl -L -o src-tauri/resources/models/silero-vad-v6.2-F32.gguf \
  https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/main/silero-vad-v6.2-F32.gguf

# Run in development
CMAKE_POLICY_VERSION_MINIMUM=3.5 bun run tauri dev

# Build a release bundle
bun run tauri build
```

[BUILD.md](BUILD.md) has the full setup and fixes for common build problems. [AGENTS.md](AGENTS.md) describes how the code is organized.

## Troubleshooting

- **The shortcut does nothing after a rebuild or reinstall.** macOS may still be holding an old Accessibility grant. See [BUILD.md → macOS Accessibility](BUILD.md#macos-accessibility-remains-enabled-after-a-local-rebuild).
- **Meetings record only your voice.** Allow Heed under **System Settings → Privacy & Security → Screen & System Audio Recording**. This needs macOS 14.2 or later.
- **Playback gets quieter while you dictate on Bluetooth headphones.** When a Bluetooth headset's microphone is in use, macOS switches it to a lower-quality two-way mode. Choose your Mac's built-in microphone in Heed and keep the headphones for output.
- **Text you copied earlier gets pasted instead of the transcript.** Open Debug with <kbd>⌘</kbd> <kbd>⇧</kbd> <kbd>D</kbd> and try **Reliable Paste**. If that doesn't help, increase **Paste Delay (After)**. The transcript is always saved in History.
- **Something else?** [Open an issue](https://github.com/alinganil/Handy/issues) with your macOS version and what you saw.

## Credits

Heed is built on [Handy](https://github.com/cjpais/Handy) by CJ Pais and its contributors. Speech recognition runs on [transcribe-cpp](https://crates.io/crates/transcribe-cpp), and voice activity detection uses [Silero VAD](https://github.com/snakers4/silero-vad). Logos provided by [Logo.dev](https://logo.dev).

Released under the [MIT License](LICENSE), the same as Handy.
