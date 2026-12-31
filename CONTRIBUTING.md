# Contributing to Renver

Thanks for wanting to help. Bug reports, ideas, code, translations and "it works on my card" reports all count.

Using AI to write code or text? That is fine with me. Read the [AI guidelines](AI_GUIDELINES.md) first; they are required for that work, and they are much stricter than this page.

## Reporting a bug or asking for something

Search the [existing issues](https://github.com/zParik/Renver/issues?q=is%3Aissue) first. If yours is there, add what you know to it. If not, [open one](https://github.com/zParik/Renver/issues/new/choose). The form asks for what helps me most. Fill in what you can and leave the rest empty; a plain issue without the form is fine too.

Write in your own language if you like, and add an English translation at the bottom. Machine translation is fine.

## Sending code

1. For a fix or a small change, open a pull request.
2. For a new feature, open an issue first, so that you don't spend a weekend on something I would build differently.
3. Say what you changed. The template helps, but you don't have to use it.
4. Say whether you tested it. If you did, name the system, graphics card and desktop. "Only on AMD" and "not tested" are both good answers. If you don't say, I will ask.

Please try your change on your own computer, and on your friends' computers if they let you. Renver behaves differently on each graphics card and desktop, and I don't have them all.

An untested pull request is not ignored, but it takes longer. Before I merge it, I have to find a computer it applies to, mine or a friend's, and test it there.

Mistakes are fine. If a test fails, the style is off or a part is missing, I will help or fix it myself. An unfinished pull request with a good idea is welcome; mark it as a draft and say where you are stuck.

## Building and testing

Test on the system you have. For the other one, use a virtual machine if you can. If you can't, say so and I will run those tests.

A virtual machine is good for the tests, the installer, the hotkeys and the settings panel. It usually has no video encoder, so recording needs a computer with a real graphics card.

### On Linux

[Build from source](docs/install.md#build-from-source) lists the packages.

```sh
cargo test --workspace
```

The Windows version can be tested here too, with MinGW and Wine. The first run also builds FFmpeg, so it takes a while:

```sh
packaging/windows/check.sh
```

### On Windows

You need three things:

- [Rust](https://rustup.rs), with the Visual Studio C++ build tools that its installer offers
- [LLVM](https://github.com/llvm/llvm-project/releases)
- FFmpeg 9.1 with its libraries: [`ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip`](https://github.com/BtbN/FFmpeg-Builds/releases/tag/latest). Unpack it to `C:\ffmpeg`, so that there is a `C:\ffmpeg\include`.

Then, in PowerShell:

```powershell
cd crates\nvr-windows
$env:FFMPEG_DIR = "C:\ffmpeg"
$env:PATH = "$env:FFMPEG_DIR\bin;$env:PATH"
cargo test -p nvr-windows -p nvr-core
cargo run --release
```

The last line starts Renver, so that you can try your change in a game. Quit the installed one first.

If the setup does not work out, open the pull request anyway and say so.

| Folder | What is in it |
|---|---|
| `crates/nvr-core` | What both versions share: buffer, MP4 files, settings panel, input overlay |
| `crates/nvr` | The Linux version |
| `crates/nvr-windows` | The Windows version |
| `crates/nvr-kms-helper`, `crates/nvr-input-helper` | Small Linux programs with extra rights |
| `packaging`, `site` | Packages, installers and the website |

## License

Renver is under the [GPL 3.0](LICENSE). What you contribute is published under it too.
