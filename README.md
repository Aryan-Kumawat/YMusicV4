# YMusic Crimson

An independent UI redesign of [YMusic V4](https://github.com/ymusic-io/YMusicV4) for Windows and Android phones.

[See the redesign and its status](https://github.com/Aryan-Kumawat/YMusicV4/pull/1) · [Browse the redesign source](https://github.com/Aryan-Kumawat/YMusicV4/tree/crimson/mobile) · [Get the Android preview](https://github.com/Aryan-Kumawat/YMusicV4/actions/runs/50880358794#artifacts)

![Watch-first Android design concepts for Home, Shorts, Music and Library](docs/crimson/android-concepts.jpg)

*Android design concepts for the Watch-first layout. The published preview predates this layout.*

## What Crimson changes

| Platform | Available on the redesign branch |
| --- | --- |
| Windows | Redesigned Home, Watch and Music screens, portrait Shorts, seek thumbnails, and timed lyrics with Line and Karaoke modes |
| Android | Crimson Home cards, a full-height Shorts viewer with vertical navigation, video-first Home, and audio-first Music |

The [draft pull request](https://github.com/Aryan-Kumawat/YMusicV4/pull/1) tracks the fork's changes. The newer Android design board shows the direction for the bottom navigation and separate playback layouts.

## Try the Android preview

1. Sign in to GitHub and open the [Android build](https://github.com/Aryan-Kumawat/YMusicV4/actions/runs/50880358794#artifacts).
2. Download the **Crimson-Android** artifact and extract the ZIP.
3. On a OnePlus 10 Pro or another ARM64 phone, choose the APK ending in **arm64-v8a-debug.apk**.

Actions artifacts expire. If the ZIP has expired, check the [Android build workflow](https://github.com/Aryan-Kumawat/YMusicV4/actions/workflows/phone.yml) for a recent successful run. Preview APKs may use different signing keys between builds, which affects whether Android can install one as an update.

The fork currently has no published GitHub Release. The official YMusic downloads and original platform documentation are available upstream. [Official releases](https://github.com/ymusic-io/YMusicV4/releases) · [Upstream README](https://github.com/ymusic-io/YMusicV4#readme)

## Credits and license

Crimson is an independent fork of [YMusic V4](https://github.com/ymusic-io/YMusicV4). Credit for the original app goes to the YMusic maintainers and contributors. This repository is distributed under [GPL-3.0](LICENSE).
