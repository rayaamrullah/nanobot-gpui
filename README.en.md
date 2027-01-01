<div align="center">

<img src="docs/ikon.png" width="96" alt="nanobot GPUI icon">

# nanobot GPUI

**A desktop client for [nanobot](https://github.com/HKUDS/nanobot) with no browser inside.**

Written in Rust with [GPUI](https://github.com/zed-industries/zed), drawn directly through DirectX.

[Bahasa Indonesia](README.md)

</div>

![nanobot GPUI in its dark theme, showing an answer with a table and a diagram](docs/gelap.png)

It connects to the nanobot gateway already running on your computer. The gateway still owns the sessions, models and agent. Only the window is different.

## What it does

- **Comfortable reading.** Tables, code and Mermaid diagrams sit in a reading column. Diagrams are rendered on your machine and sent nowhere.
- **Agent work, folded.** Dozens of steps collapse into one line such as "8 steps · 23 s", and open when you need them.
- **Reply to several messages at once.** Each one gets a number, so you can write "second one: agreed".
- **Topics.** Search down to message text, pin, branch, archive, and open up to four side by side.
- **Message queue.** Messages sent while the agent is busy wait their turn.
- **Automations.** View, edit, pause and run them, also on a calendar.
- **Files and voice.** Paste, drop, or record.

Signal and Telegram conversations can be read too. Replies written here stay here and are not delivered to those apps.

The interface is available in Indonesian and English. The theme follows Windows, or you can pick one in Settings.

## Size

Measured on one Windows 11 laptop, release build: the window appears in about 0.4 s, RAM is 77 to 95 MB in normal use, and the file is about 67 MB, nearly half of it the Mermaid renderer.

## Getting started

You need Windows 11, [Rust](https://rustup.rs) with the MSVC toolchain, and nanobot with its gateway and WebUI enabled. There are no prebuilt binaries yet.

```powershell
git clone https://github.com/rayaamrullah/nanobot-gpui
cd nanobot-gpui
cargo build --release
powershell -ExecutionPolicy Bypass -File assets\pintasan.ps1
```

The last line creates "nanobot GPUI" shortcuts on the Desktop and in the Start Menu. They point to `target\release`, so keep that folder.

Start the gateway with `nanobot gateway`, then open the app. The address and secret are read from `~/.nanobot/config.json`, which the app never edits directly.

## Limits

- Tested with nanobot 0.5.1. The WebUI protocol can change at any time, and other versions may not work.
- Only tried on Windows 11.
- Access keys, model providers, channels, MCP servers and skill installs stay in the WebUI.
- Drafts and queued messages are lost when the app closes.
- Voice recordings are transcribed by whichever service you configured in nanobot.
- Real microphones and remote servers over SSH are not fully tested.

## About

A personal project, not affiliated with the nanobot team. It is vibe coded: Claude wrote the code, while the direction, decisions and daily testing are mine. Bug reports are welcome, with no promise on response time.

Code comments and design notes are in Indonesian. License: [MIT](LICENSE).
