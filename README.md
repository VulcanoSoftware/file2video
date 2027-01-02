# file2video

tool that turns any file into an H.264 MP4 video and restores it byte for byte. Double-click it for a simple window, or use it from the command line, where encryption is the default and can be turned off with `--no-password`.

**How it works:** the file (and its name) is encrypted with AES-256-GCM (optional with `--no-password`), protected with Reed-Solomon error correction, and stored as the pixels of an H.264 video. The video is about 2% larger than the file, and needs no video encoder. Files that can be compressed are compressed first, so their videos are often smaller than the file. The file can also be [hidden in another video](#stealth-mode), or made to [survive YouTube](#videos-for-youtube-and-other-sites). Decoding reverses the process and publishes the output only after the password and integrity checks pass.

## Requirements

- A prebuilt binary from [GitHub Releases](https://github.com/VulcanoSoftware/file2video/releases) (no Rust or Python needed).
- Nothing else. FFmpeg, which reads and makes most kinds of video, is [inside the program](#built-in-ffmpeg).

A regular video needs no encoder and no GPU. Where a video encoder is used, a GPU is used automatically when available (for example, an AMD GPU on Windows uses AMF).

## Built-in FFmpeg

The released programs contain `ffmpeg` and `ffprobe`, so everything works without installing anything and without internet, also when the computer has no FFmpeg or an incomplete one.

- An operating system can only start a program from a file. So the first job that needs FFmpeg unpacks it, once, to a folder `ffmpeg-<id>` in `%LOCALAPPDATA%\file2video` (Windows) or `$XDG_CACHE_HOME/file2video` or `~/.cache/file2video` (Linux and macOS). That takes about a second and 60 to 80 MB. You can delete that folder; it comes back when it is needed. Set the `FILE2VIDEO_CACHE` environment variable to choose another place.
- The first time that file2video needs FFmpeg after it starts, it checks that both programs are still exactly the ones that it brought, and repairs them when they are not. It does not check them again until you start it again. On Linux and macOS it does not use a folder that other users can change. On Windows it does not look at the rights: when you set `FILE2VIDEO_CACHE` there, choose a folder that only you can change. When the folder cannot be used, or programs cannot start from there, it tries the folder for temporary files and then the folder that it is in itself.
- It is always the same FFmpeg, whatever is installed on the computer. `--ffmpeg <PATH>` uses another one.
- **GPUs:** it can use those of AMD, NVIDIA and Intel on Windows, those of NVIDIA on Linux, and VideoToolbox on macOS. On Linux, AMD and Intel GPUs need libraries of the system. With such a GPU, `encode` and `benchmark` use the FFmpeg of the system when that one supports the GPU, and otherwise [download one](#ffmpeg-auto-download). When that does not work, or with `--no-download`, the built-in one makes the video with the processor. `linux-static` has no GPU support.
- It reads all common video files, with AV1 too. It has no network support and no other encoders than file2video needs.
- [`scripts/build_ffmpeg.sh`](scripts/build_ffmpeg.sh) builds it from fixed versions of the source code of FFmpeg, x264, libvpx, dav1d and zlib. FFmpeg is a separate program with its own license, the GPL version 2 or later; `FFMPEG-LICENSE.txt` in every download has the text.

## FFmpeg auto-download

This is for a program that you built yourself, without [FFmpeg inside](#built-in-ffmpeg), and for AMD and Intel GPUs on Linux.

`encode` and `decode` need FFmpeg, and GPU-accelerated encoding needs a build that includes hardware H.264 encoders. When the FFmpeg on the `PATH` is missing or not complete (no ffprobe, no libx264, or no hardware encoder for your GPU), the tool downloads a full static build on first use and caches it:

| System | Source | Cached in |
| --- | --- | --- |
| Windows x64 | [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases/tag/latest) (includes AMF, NVENC, Quick Sync) | `%LOCALAPPDATA%\file2video` |
| Linux x64 / ARM64 | [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases/tag/latest) (includes VA-API, NVENC, Quick Sync) | `$XDG_CACHE_HOME/file2video` or `~/.cache/file2video` |
| macOS | [evermeet.cx](https://evermeet.cx/ffmpeg/) | as on Linux |

To install it yourself: `winget install --id Gyan.FFmpeg -e` on Windows (then reopen your terminal), `sudo apt install ffmpeg` on Ubuntu and Debian, `brew install ffmpeg` on macOS. It needs `libx264`, `libvpx-vp9` and `ffprobe`. If FFmpeg is not on your `PATH`, pass `--ffmpeg /path/to/ffmpeg`; `ffprobe` is looked up next to it unless you set `--ffprobe`. FFmpeg versions before and after 5.1 are both supported.

- Downloading needs `curl` (or `wget`) and `tar`, on Linux also `xz`. Windows 10+ and macOS have them; when a Linux system does not, file2video offers to install them. Archives are fetched over HTTPS from the sources above.
- On Linux the download needs glibc 2.28 or newer. Elsewhere, for example on Alpine, file2video offers to install FFmpeg with the system's package manager.
- The hardware encoder support is compiled into the downloaded FFmpeg build. The GPU also needs a driver; see [GPU drivers](#gpu-drivers).
- Set the `FILE2VIDEO_CACHE` environment variable to choose the cache location, pass `--no-download` to keep everything local, or `--ffmpeg <PATH>` to use a specific FFmpeg. When no download is possible, the tool continues with the FFmpeg on your system as before.
- Regular videos and `--online` without a background need no FFmpeg to encode, and regular videos need none to decode, so nothing is downloaded for those.
- The download happens once; later runs reuse the cached build. Delete the cache directory to force a fresh download of the current build.

## Install

Download the archive for your system from [Releases](https://github.com/VulcanoSoftware/file2video/releases), verify it against the `.sha256` file next to it, and extract it.

| System | Archive |
| --- | --- |
| Windows x64 | `file2video-<version>-windows-x86_64.zip` |
| Linux x64 / ARM64 | `file2video-<version>-linux-x86_64.tar.gz` / `-linux-aarch64.tar.gz` |
| Alpine, NixOS and other Linux x64 | `file2video-<version>-linux-static-x86_64.tar.gz` (command line only, no window) |
| macOS Intel / Apple Silicon | `file2video-<version>-macos-x86_64.tar.gz` / `-macos-aarch64.tar.gz` |

The Linux builds run on every distribution with glibc 2.17 (2012) or newer, such as Ubuntu, Debian, Fedora, RHEL, Arch and openSUSE.

## The window

Double-click `file2video` (or start it without arguments) to use it without a terminal:

- **Create a video:** drop a file on the window, choose *Compact* (smallest and fastest, looks like noise) or *Stealth* (hidden in a video you choose, or in fire, rain, snow or northern lights that file2video draws) and click *Create video*. A password is optional here: without one, anyone with the video can restore the file.
- **For websites:** tick them under *Websites*: YouTube, Odysee, Rumble, VK Video, Rutube, Bilibili or Niconico. You can tick several: one video then goes to all of them at the same time. It becomes a video that all of them accept, and the window shows everything that each website needs. You get a link from each, and pasting the link of one of them under *Restore a file* is enough to get the file back. A large file can need several videos; then you need the links of all its videos on that website, which the window shows together.
  - **YouTube, Odysee, VK Video and Rumble:** file2video uploads the video itself. The first time, the window helps you to connect your account; after that it stays connected. *Upload a video that is ready* sends one that you made earlier. Rumble shows such a video to everybody, so there you first choose *file2video uploads it when it is ready*. When one website refuses the video, the others still get it, and a button sends it again to only that one. See [Straight to and from YouTube](#straight-to-and-from-youtube) and [Other websites](#other-websites).
  - **Rutube, Bilibili and Niconico:** when the video is ready, a button opens the page where you upload it.
  - **Another site?** Tick *Survives YouTube and other sites that compress videos*: those destroy the normal kinds.
- **Restore a file:** drop the video on the window and click *Restore file*. The original name comes back, and existing files are never overwritten.

More that the window can do:

- **Several files and folders:** drop them together, or click *Add files* or *Add a folder*. Each becomes its own video, one after the other, and one that fails does not stop the rest. Or tick *Put everything in one video*. A folder is always one video, and comes back as a folder.
- **Only some files back:** click *What is in it?* on a video with several files, tick the ones you want and restore only those.
- **Look before you restore:** *What is in it?* also shows photos and text files right in the window. *Search in the files* finds words in the names and in plain text (not in PDF or Word files). The video is checked first, and nothing of your files is written to the disk.
- **Use the files without restoring them:** *Open as a drive* (Windows) or *Open as a folder* shows all files read-only until you click *Close*. See [`open`](#open-input).
- **Put more files in a video:** also under *What is in it?*. The old video only goes away after the new one was checked completely.
- **Play it** plays a video in the window, without sound. *Open in your own player* gives the sound too.
- **What to expect:** before you start, the window shows about how large and how long the video becomes. After the first larger video of a kind it also knows how long that takes on your computer; it keeps those speeds in its cache folder and sends them nowhere.
- **An example of stealth:** tick *Show an example* to see a piece of the background without and with your file, and move the slider until you like it. It moves like the real video, because some patterns only show then.
- **Passwords:** the window says how strong a password is, and *Make a strong one* makes a random one. Copy it to a safe place, because nobody can recover it.
- **Check the video afterwards** reads the finished video back and compares every byte with your file. After that you can delete the file safely.
- **Spread a large file** over several videos. To restore, choose one of the videos (the others are found when they are in the same folder and kept their names) or drop all of them, in any order.
- **After an interruption**, choose the same file again: a stealth video or a video for websites continues where it stopped, and so does a file in several videos. *Start over* forgets the earlier job.
- **Pause** lets a job stand still until you click *Continue*, and *Keep the computer usable* makes it use half of the processor and wait for every other program.
- **When it is ready** and you are in another window, you get a notification (on Windows the button in the taskbar flashes). While a job runs you can also tick *Shut the computer down when everything is ready*. That only happens when everything worked, and you have a minute to stop it.
- **What is in it?** and **Only check it** look into a video without restoring it.
- **The queue:** drag files by the dots in front of them to change the order, or select the dots and use the arrow keys.
- **Several videos at the same time:** when the computer has enough processor threads and memory, the window makes up to four videos of the queue at once. Measured with 4 threads, that makes small files twice as fast and stealth videos 1.1 to 1.3 times. Large files with a compact video still go one by one, because they wait for the disk, and so does everything with *Keep the computer usable* or a log file.
- **All numbers:** while a job runs, the window shows everything it knows: the data, frames and playing time so far, the speed now and on average, the size, bit rate and size per frame of the new video, and how busy the computer is, with a graph of the speed. Point at the graph to see its numbers. Making a video, reading it back (*Reading back your video*) and uploading it to YouTube each have their own title, numbers and graph. For the upload those are also the pieces, how long YouTube takes to answer, the time spent waiting for the video, and what had to be sent again.
- **Colours:** choose light, dark, black, sand or your own background, and a colour for the buttons. The window remembers it.
- **Tour:** the first time, a short tour shows where everything is. You can skip it and open it again with *Tour*.

You can also drop a file on the program itself: a video opens *Restore a file*, anything else opens *Create a video*. The first time, file2video measures which encoder settings work best on your computer and remembers them in its cache folder.

- **Windows:** a console window may flash for a moment, because the same program is also the command-line tool. If SmartScreen appears, choose *More info* → *Run anyway*.
- **macOS:** allow the unsigned program once with `xattr -d com.apple.quarantine ./file2video`. Finder opens a Terminal window next to it.
- **Linux:** the window needs X11 or Wayland. Missing system libraries are installed after you agree, and when OpenGL or Wayland does not work, file2video tries software rendering and X11 by itself. Without a screen, the program prints its help instead.

Tick *Write a log file* to save everything the program does in `file2video-log.txt`, in the same folder as the result. Attach that file when you report a problem. New runs are added at the end, so the names of files from earlier runs are in it too: delete the file first when you only want to share the last one.

## Quick start

```sh
./file2video estimate archive.zip                  # frames and duration, writes nothing
./file2video encode archive.zip archive.mp4        # asks for a password (twice)
mkdir recovered
./file2video decode archive.mp4 recovered          # asks for the password, restores archive.zip
```

On Windows, use `.\file2video.exe` in PowerShell. To check the result:

```powershell
Get-FileHash .\archive.zip, .\recovered\archive.zip
```

Or let file2video do that: `encode --verify` reads the finished video back and compares every byte with the file.

## Commands

### `encode <INPUT>... <OUTPUT>`

Encrypts `INPUT` and writes the video to `OUTPUT`. `OUTPUT` must not exist yet, except with `--add`. `INPUT` can also be a folder, or several files and folders: see [Folders and several files](#folders-and-several-files).

| Option | Default | Description |
| --- | --- | --- |
| `--width`, `--height` | `1920`, `1080` | Storage grid that sets the per-frame capacity. Even numbers, at most 8192 per side and 35.4 megapixels, divisible by the block size. The MP4 itself is stored at cell resolution (256×256 or larger, one cell per pixel) and upscaled while viewing. |
| `--block-size` | `8` | Pixels per bit. One of `8`, `10`, `12`, `16`, `20`. Larger blocks hold less data per frame, so the video gets longer. |
| `--fps` | `30` | Frames per second (1–60). |
| `--cells` | off | Draw the data as cells with 16 brightness levels and compress those with a video encoder, like older versions of file2video. Those can read it, but the video is about 1.65 times the size of the file and several times slower. `--crf`, `--preset`, `--compress`, `--chroma`, `--intra` and an explicit GPU `--gpu` imply this. See [Size, duration and disk space](#size-duration-and-disk-space). |
| `--crf` | `8` | x264 quality (0–51, lower is better). This mode caps the quality at 8 (4–5 with `--intra`, and slightly lower for the fastest presets) because every cell must survive H.264 quantization exactly. |
| `--preset` | `faster` | x264 preset, `ultrafast` to `veryslow`; also selects the speed tier of the hardware GPU encoders. Encrypted cells are noise, so from `faster` upwards the CPU encoder skips x264's motion search and lookahead (they cost time without saving bits). `ultrafast` is roughly 2.5x faster than the default for a ~20% larger MP4. |
| `--chroma` | off | Also store data in the U and V color planes: +50% capacity per frame with about the same compression, so roughly a third fewer frames and a third faster to encode and decode. Verify with `benchmark` or a round trip, since hardware encoders handle color planes differently. |
| `--intra` | off | All-intra encoding (`-g 1`): every frame is independent, which makes decoding 20–40% faster at the cost of a somewhat larger MP4. The quality cap drops to 5 (4 with `veryfast` and `veryslow`) to keep the error-correction margin. |
| `--ecc-symbols` | `4` | Reed-Solomon parity bytes per 255-byte codeword (1–127). Half of them can be repaired. Other kinds of video have another default: 32 with `--cells` (or what `--compress` sets), 16 with `--online`, 48 with `--stealth`, 4 with `--stealth-dense` (16 together with `--h264`) and 64 for [block pairs](#block-pairs). |
| `--compress` | off | Smaller-output profile: `light`, `medium` or `high`. |
| `--split <SIZE>` | off | Spread the file over several videos, each with at most this much of it: a size such as `500MB` or `4GB`, or a website such as `youtube` or `rumble` for the longest and largest video that it accepts (with `--online`, except for `odysee`). With several, such as `youtube,rumble`, all of them accept the videos; the websites of `--youtube`, `--vk`, `--site` and so on always count too. See [Several videos, and continuing a job](#several-videos-and-continuing-a-job). |
| `--missing <WHAT>` | none | When a job with `--split` continues and videos that it made earlier are gone: `moved` when you put them somewhere else, or `again` to make them once more. Without this, the job does not end well. For some of the parts, give their numbers: `moved:1,3-5`. |
| `--photos <BOOL>` | `true` | Make JPEG photos about 20% smaller, also inside a folder. They come back byte for byte. See [Photos](#photos). |
| `--add` | off | `OUTPUT` is a video that exists: put the files in it too. See [Adding files to a video](#adding-files-to-a-video). |
| `--verify` | off | Read the finished video back and compare every byte with the file, so that you can delete the file safely. A video that fails is removed. |
| `--pbkdf2-iterations` | none | Protect the password with PBKDF2-HMAC-SHA256 and this many iterations (1–10,000,000) instead of with Argon2id. `--cells` always uses PBKDF2 (600,000 iterations by default), because older versions know nothing else. |
| `--no-password` | off | Store the file without encryption: anyone who downloads the video can read it. A SHA-256 integrity check still protects against damaged videos; decoding never asks for a password. |
| `--optimise <TARGET>` | off | Pick the best measured backend and frame mode for this machine: `smallest`, `fastest` or `balanced`. See [Calibration and automatic optimisation](#calibration-and-automatic-optimisation). In stealth mode with `--h264` it measures the encoders on your own background; the VP9 video of the default is always written in the same way. A regular video needs no encoder, so there it only has an effect with `--cells`. |
| `--online` | off | Make a video that survives websites which compress it again, such as YouTube. Holds much less per second. Works with and without `--stealth`. See [Videos for YouTube and other sites](#videos-for-youtube-and-other-sites). |
| `--youtube[=<PRIVACY>]` | off | Upload the video to your YouTube channel while it is being made, as `unlisted` (the default), `private` or `public`. Turns on `--online` and `--split youtube`. See [Straight to and from YouTube](#straight-to-and-from-youtube). |
| `--odysee[=<WHO>]` | off | Upload the video to Odysee when it is ready, as `unlisted` (the default) or `public`. Works with every kind of video, because Odysee keeps it as it is. Turns on `--split odysee`. See [Other websites](#other-websites). |
| `--vk[=<WHO>]` | off | Upload the video to VK Video when it is ready, as `unlisted` (the default) or `public`. Turns on `--online` and `--split vk`. See [VK Video](#vk-video). |
| `--rumble` | off | Upload the video to Rumble when it is ready. **Everybody can see it there**, with the name of the file. Turns on `--online` and `--split rumble`. See [Rumble](#rumble). |
| `--site <WEBSITE>` | off | Make videos that a website accepts, to upload yourself: `youtube`, `odysee`, `rumble`, `vk`, `rutube`, `bilibili` or `niconico`. Several with a comma: `rutube,bilibili`. Turns on `--online` (not for `odysee`) and `--split <WEBSITE>`. See [Other websites](#other-websites). |
| `--stealth <VIDEO>` | off | Hide the data as a faint luma layer over a background video, or over a [background of file2video itself](#backgrounds-that-come-with-the-program), instead of storing cells; decoding is blind and does not need that video again. See [Stealth mode](#stealth-mode). |
| `--stealth-block <PIXELS>` | none | Stealth mode only: use the older layer of block pairs, with this block size (even, 2–16). It is several times larger and slower than the default layer. See [Block pairs](#block-pairs). |
| `--stealth-intensity <LUMA>` | `25` | Stealth mode only: the data layer's outer luma level (5–50). Higher values make the layer more visible, but the video survives a stronger second compression and usually gets smaller. See [Stealth mode](#stealth-mode). |
| `--stealth-dense` | off | Stealth mode only: store as much data as possible. The video is usually 10 to 20% larger than the file instead of about twice as large, but it does not survive another compression (YouTube, chat apps). See [The dense layer](#the-dense-layer). |
| `--stealth-gaps` | off | With `--stealth-dense --h264`: leave every eighth frame without data. Usually smaller than without gaps over a calm background, but the noise flickers, and the VP9 video of the default is smaller still. See [The dense layer](#the-dense-layer). |
| `--h264` | off | With `--stealth` or `--online`: make an H.264 video, which also plays on iPhones and in QuickTime. The VP9 video of the default is about half as large. `--crf`, `--preset` and an explicit GPU `--gpu` imply this. See [VP9 or H.264](#vp9-or-h264). |
| `--stealth-no-audio` | off | Stealth mode only: leave the looping background's audio out of the output instead of muxing it as AAC 192 kbit/s. Slightly smaller MP4; the data layer is unaffected. See [Stealth mode](#stealth-mode). |

`--compress` sets preset and parity together: `light` = `slow` / 64, `medium` = `slower` / 32, `high` = `veryslow` / 16; CRF stays capped at 8 (4–5 with `--intra`, and slightly lower for the fastest presets). Explicit `--crf`, `--preset`, `--chroma`, `--intra` and `--ecc-symbols` override the profile. These profiles reduce the error-correction margin.

#### Folders and several files

```sh
./file2video encode photos photos.mp4                     # a folder with everything in it
./file2video encode a.pdf b.pdf notes trip.mp4            # comes back as the folder "trip"
./file2video info photos.mp4                              # lists the files
./file2video decode photos.mp4 . --only 2024/beach.jpg    # one file
./file2video decode photos.mp4 . --only 2024 --only a.txt # a folder in it, and a file
```

- The files are never put in a zip file first: they are read while the video is made, and written while it is read.
- Names, folders (also empty ones), dates and, on Linux and macOS, whether a file is a program come back. Links and special files are left out, with a warning. Names that cannot exist on the computer where you restore get another name.
- `--only` saves disk space but not time: the whole video is still read, because only that proves that nothing was changed.
- All other options work too, such as `--split` and `verify --original <FOLDER>`.
- Versions of file2video without this feature refuse these videos.

#### Adding files to a video

```sh
./file2video encode more.pdf 2025 photos.mp4 --add        # puts them in photos.mp4 too
```

- The bytes in a video depend on each other, so it cannot simply grow. file2video restores the files to a temporary folder next to the video that only you (and on Windows also the system and administrators) can open, makes a new video with everything, and reads that back byte for byte. Only then the new video takes the place of the old one; whatever goes wrong before that, the old video stays as it is. A disk that does not keep other users out, like most USB sticks, does not do that for the temporary folder either; file2video warns about it when the video has a password. If another program puts its own file there while that happens, that file keeps the name; the videos get other names, and file2video says which. The old video also stays, under another name, when a program still has it open for writing, or when Linux or Windows cannot tell that, for example on some network disks. macOS never tells it, and also on Linux and Windows a program can start writing just after file2video looked. So do not let another program write in the video while files are added: what it writes can be lost. The same people can open the new video: it gets the rights and the access control list of the old one, and on Linux and macOS also its owner and group. When that is impossible, for example because the video is of another user, the old video keeps its place, and the new one gets another name and is only for you, on Windows also for the system and administrators (file2video says so when the disk cannot do that).
- That takes as long as restoring and making the whole video, and free disk space for all files and the new video. When the computer stops halfway, a folder `.file2video-…` can stay behind next to the video; it has restored files in it, so delete it. But first look for a folder `old-…` in it, and move the video in there to a safe place: that can be the only copy of the old video, also when there is a `photos.mp4`.
- The password and the kind of video stay the same, unless you ask for another kind yourself with `--online` or `--stealth`. A stealth video needs its background again (`--stealth background.mp4`), because that is not in the video. Other options, such as `--width` or `--ecc-symbols`, are not remembered: give them again.
- Two commands that add something to the same video wait for each other. The same is true for two commands that make the same videos with `--split`. Some network disks cannot arrange that; there the old video stays, and the new one gets another name.
- A name that is in the video already is refused; nothing is ever replaced. A video with one file becomes a video with a folder. Nothing can be added to a file in several videos.

#### Photos

A JPEG photo is compressed already, so ordinary compression gains nothing. file2video replaces only the last step of that compression by a better one ([Lepton](https://github.com/microsoft/lepton_jpeg_rust)), which makes most photos 18 to 25% smaller. Before that is used, every photo is restored and compared, and a photo that does not come back exactly or does not become smaller is stored as it is.

- It takes time: about 5 MB/s for every processor core while making the video, and 10 MB/s while restoring. With `--photos false` a regular video of many photos is ready much sooner.
- It is only used when at least a tenth of the bytes are photos, and never with `--cells`, which older versions must be able to read. Versions of file2video without this feature refuse the video.

#### Several videos, and continuing a job

```sh
./file2video encode disk.img disk.mp4 --online --split youtube --verify
./file2video decode disk.part1of4.mp4 recovered      # finds the other three next to it
```

- The videos are called `disk.part1of4.mp4` and so on. Every one is a normal video that can be restored in any order. Files over 64 GB, too large for one video, can be stored this way.
- **After an interruption** (cancelled, a crash, no power), give the same command again. Videos that are ready stay, and only the one that was being made starts again. A small file, `disk.mp4.file2video-resume`, remembers how far the job is until everything is ready. You may move a video away when it is finished. file2video cannot know whether it was moved or lost, so when the job continues later, it makes the other videos and then stops with a list of those that are not in their place. Give the same command again with `--missing moved` when you still have them, or with `--missing again` to make only those once more; the window asks it before it continues. When a file with the name of a finished video has another size or date than that video had, it is read back first, and the job stops when it is not right. Another file with the same size and date is only noticed with `--verify`. With `--verify`, all videos that are still there are read back once more; one that you moved away (`--missing moved`) counts when it was right before. It contains no password, only a way to recognise it that is as hard to guess as the password of the videos.
- The file must not change in between, and the size and the password must be the same.
- **To restore**, give one of the videos when all of them are in one folder with their own names. Otherwise name them all, or their folder: `decode a.mp4 b.mp4 c.mp4 recovered`. When some are missing, the others are restored and wait as hidden files (`.file2video-…`) in the output folder; run `decode` for the missing ones and the file is complete. These hidden files are not encrypted, and they become a part of the file, so use a folder that nobody else can read or change.
- **One video continues halfway** when it is a stealth video or a video for websites in VP9 (the default), or a grey video for websites. While it is made, the finished pictures are also kept in `disk.mp4.file2video-partial`, so there must be room for about twice the video. That only happens for jobs of more than about half a minute, and the file disappears when the video is ready. Like the video, it is encrypted. Give the same command with the same file, password and options to continue, or delete that file to start again.
- A regular video starts again, because making it is as fast as copying the file. `--cells` and stealth videos with `--h264` cannot continue halfway, and restoring one video always starts at the beginning; use `--split` when that takes hours.

### `benchmark [INPUT]`

Measures every relevant configuration on this machine: each available backend × each mode (default, `--intra`, `--chroma`, both), then prints a table with frames, encode/decode wall time and speed in MB/s, MP4 size and data/MP4 efficiency. Without a positional INPUT file it generates pseudo-random payload of `--size` MiB (default 8). Not affected by `--compress`; the password/PBKDF2 speed is not representative because a fixed low iteration count is used.

```sh
./file2video benchmark                          # all backends x all modes on an 8 MiB payload
./file2video benchmark --gpu amf --size 64      # only AMF (plus CPU for comparison), 64 MiB
./file2video benchmark archive.zip              # real file, e.g. to check its MP4 size
```

The complete result table is always saved to the calibration file (default `file2video-calibration.conf` in the working directory), so the run doubles as machine calibration for [`--optimise`](#calibration-and-automatic-optimisation).

Backends whose trial encode fails (for example when a GPU driver is missing) are listed with their FFmpeg error. Run it before choosing `--chroma`/`--intra` to see what is fastest on your machine.

## Calibration and automatic optimisation

Every machine encodes differently: on a desktop with a strong GPU, AMF/NVENC/Quick Sync can be several times faster than the CPU; on other machines the all-intra CPU encoder wins on file size and decode speed. `benchmark` measures all of these combinations, stores the results in a small calibration file, and `--optimise` makes every encode automatically use the best one for *this* machine:

| Target | Meaning |
| --- | --- |
| `--optimise smallest` | Pick the measured configuration that produces the smallest MP4 for the payload. |
| `--optimise fastest` | Pick the measured configuration with the lowest encode + decode time. |
| `--optimise balanced` | Pick the best combination of speed and size (both normalised against the other candidates). |
| `--optimise off` | Default: always use exactly the flags and config values you passed. |

### VP9 or H.264

The robust and the dense layer, and `--online`, make a VP9 video in an MP4 file by default. Two properties of VP9 make that about half as large as H.264:

- **Hidden pictures.** A VP9 video can contain pictures that are never shown. FFmpeg (`libvpx-vp9`) encodes a clean, small version of the background, and file2video turns each of its frames into a hidden one. The data lies on top of that, in a shown frame of its own. So the noise of one frame never disturbs the prediction of the next, and is paid for only once.
- **Exact results.** VP9 defines every pixel down to the last bit. file2video writes the frames with data itself, calculates what every decoder will make of them, and changes the values of a block until all of them mean the right thing. An ordinary encoder does not know which differences matter, and needs a much higher quality to keep them.

VP9 plays in VLC, mpv, Chrome, Edge, Firefox and on Android. It does **not** play on iPhones or in QuickTime; use `--h264` for those. That also happens when FFmpeg has no `libvpx-vp9`. `decode` reads both. Versions of file2video before VP9 cannot read the new videos.

### The dense layer

`--stealth-dense` is the choice for a small video. Measured with a 720p background on four CPU cores at 2.1 GHz (the first row with 1 GB at the default intensity, the others with 40 MB at 40):

| Layer | Video size | Encoding speed |
| --- | --- | --- |
| Dense layer, talking and game recordings | 1.07x the file | 21 MB/s |
| With `--h264` | 2.0x the file | 5.9 MB/s |
| With `--h264 --stealth-gaps` | 1.5x the file | 6.8 MB/s |

- VP9 stores a picture as 8×8 blocks of 64 waves. Every wave carries one of three meanings: whether its strength, counted in steps, leaves 0, 1 or 2 after division by three. Moving it to the right one takes a change of at most one step, and saying "one down, nothing or one up" takes just as many bits as the data itself.
- **This is close to the limit.** Data that cannot be compressed can never take less than 1.0x its size. Of the 7% on top of that, 2% is error correction and block headers, 1% is lost where a value needs more than one step, and the rest is the background.
- Every frame carries data, so the noise is equally strong all the time.
- Very dark and very bright parts of the background become a little lighter and darker. Without that room whole blocks have to move, which shows as spots and takes more bytes.
- 4 parity symbols are enough by default, because the pixels are known exactly.
- A lower intensity uses smaller steps and, below 15, fewer waves. That hides the layer better and makes the video larger: 1.07x the file at 25, 1.16x at 15 and 1.7x at 5.
- Backgrounds of hard black and white dots are the worst case: 2 to 3 times the file.
- Any second compression destroys the data. With `--stealth-block`, `--intra` or an explicit GPU encoder, `--stealth-dense` means [block pairs](#block-pairs) with sixteen levels (four bits) instead. Files that would not fill an eighth of a frame use block pairs too, because those are smaller then.

With `--h264` this layer moves up to 28 coefficients per block to nearby values that spell the data, two coefficients per byte, and x264 stores the result at a fixed quality (`--crf` sets the QP) with 16 parity symbols. With `--stealth-gaps` every eighth frame is the plain background and the others are predicted from those only, which saves space over calm backgrounds, but the noise visibly flickers.

### The robust layer

Without `--stealth-dense` the data can survive another video encoder. Measured with a 720p background at intensity 40 on four CPU cores (12 MB file; 1.2 MB for the block pairs):

| Layer | Video size | Encoding | Decoding |
| --- | --- | --- | --- |
| Robust layer | 1.8x the file | 1.3 MB/s | 4.0 MB/s |
| With `--h264`, preset `faster` | 4.5x the file | 1.3 MB/s | 3.4 MB/s |
| With `--h264 --preset medium` | 3.6x the file | 0.7 MB/s | 3.1 MB/s |
| Block pairs of 4 pixels (an earlier default) | 22x the file | 0.2 MB/s | 0.7 MB/s |
| Block pairs of 6 pixels | 59x the file | 0.1 MB/s | 0.3 MB/s |

- It stores one bit in each of the nine lowest frequencies of every 8×8 block (eight with `--h264`): whether the coefficient lies in an even or an odd interval. The intervals are so wide (4.5 to 5 times the intensity) that a second, coarser encoder rarely moves a value into the next one. The average brightness of a block does not change.
- 48 parity symbols are the default. They take a quarter of the space, and are what makes this layer sturdy.
- With `--h264` every frame is a key frame, and the quality is fixed (`--crf` sets the QP).
- An explicit GPU encoder, `--stealth-block`, or a very small video (under 711 blocks of 8×8 pixels) gives [block pairs](#block-pairs) instead. Older versions of file2video cannot read this layer. This version still reads all older videos.

**What it survives.** At 720p, intensity 40 and 30 fps, the data came back after x264 at CRF 33, slightly more than with `--h264`. It did **not** come back from CRF 35 or from a limit of 8 Mbit/s, and neither did the block pairs. Sites such as YouTube often go lower than that; [`--online`](#videos-for-youtube-and-other-sites) is made for those. With this layer, what helps most is a lower frame rate, because it leaves more bits for every frame:

| Settings at 720p | H.264 at 8 Mbit/s | 5 Mbit/s | 2.5 Mbit/s | 1.5 Mbit/s | VP9 at 5 Mbit/s |
| --- | --- | --- | --- | --- | --- |
| `--stealth-intensity 50 --ecc-symbols 96` (30 fps) | lost | lost | lost | lost | lost |
| `--stealth-intensity 50 --ecc-symbols 127 --fps 10` | restored | restored | lost | lost | restored |
| `--stealth-intensity 50 --fps 5` | restored | restored | restored | lost | restored |
| `--stealth-intensity 50 --ecc-symbols 127 --fps 5` | restored | restored | restored | lost | restored |

These are measurements with FFmpeg, not with the sites themselves. A site that also scales the picture destroys the data. Always try a small file first. The background moves less smoothly at a low frame rate, and the video takes longer to play.

### Block pairs

This layer of earlier versions stores data in brightness differences between neighbouring blocks. `--stealth-block <PIXELS>` or an explicit GPU encoder selects it. How it works:

- `benchmark` always writes `file2video-calibration.conf` in the working directory (change the location with `--calibration <PATH>`). It contains one measurement line per backend × mode (frames, payload, encode/decode seconds, MP4 size) plus `failed` lines for the combinations that do not work (for example a GPU driver that is missing).
- When you run `encode` with `--optimise` and no fresh calibration file exists yet, the tool first calibrates itself: it generates an 8 MiB pseudo-random payload, measures every backend × mode, saves the file, and continues with the winner.
- With `--stealth --h264`, `--optimise` measures stealth itself instead: it encodes and restores about 100 frames over *your* background with several CPU presets and every working GPU encoder (only block pairs can use a GPU), and picks from the encoders that restored the sample without needing the decoder's last-resort repairs. An explicit `--preset`, `--crf` or `--gpu` limits what is measured. The results are saved per background and layer (`stealth = ...` lines), so the next encode with the same settings starts right away.
- You do **not** have to benchmark again every time: the calibration file is reused as long as it is fresh. It records a **fingerprint** of your machine — OS and CPU architecture, CPU model, thread count, GPU names and driver versions, and the FFmpeg version. A hardware upgrade, a GPU driver update, or a different FFmpeg build changes the fingerprint, so the next `--optimise` encode automatically recalibrates once and saves the new results.
- With `--gpu <backend>` set, `--optimise` only chooses the frame mode (`--intra`/`--chroma`) within that backend; with `--gpu auto` (default) it may also choose between GPU backends and the CPU.
- Supported but overridden by explicit flags: `--chroma`/`--intra`, when passed, restrict the candidates to those that honour them.
- `estimate` shows which configuration `--optimise` would pick on this machine; it only reads the calibration file and never benchmarks.
- Encoding failures are retried once: when a configuration that `--optimise` selected turns out to fail (mid-encode FFmpeg errors do exist, see the AMF chroma note at [GPU acceleration](#gpu-acceleration)), the tool prints a warning and finishes the encode with your configured settings.

## Videos for YouTube and other sites

YouTube, social media and chat apps compress every video again, often to one or two megabits per second. That destroys the normal kinds of video. `--online` makes one that survives:

```sh
./file2video encode notes.zip upload.mp4 --online                             # grey noise, holds the most
./file2video encode notes.zip upload.mp4 --online --stealth gameplay.mp4      # hidden in a video
./file2video decode downloaded.webm notes.zip                                 # MP4, WebM or MKV, any size
```

Download the video at the highest quality you can get. It can be much larger than the video that you uploaded: YouTube made 22 GB of one of 3.3 GB. **Always try a small file first:** upload it, download it and restore it before you rely on it.

| At 1080p | Data per second | 1 MB takes | Video size |
| --- | --- | --- | --- |
| `--online` | 35 KB | 29 seconds | about 2.4x the file (4.2x with `--h264`) |
| `--online --stealth` | 21 KB | 48 seconds | about 3.5 to 4.5x the file (18 to 28x with `--h264`) |

Documents and other files that can be compressed take less. The videos are long, so this suits documents and archives, not gigabytes.

A video that would take more than ten minutes gets pictures of up to 1920×1080, and one that would still take more than an hour up to 3840×2160, which hold four times as much. 1 GB over a background is then about 3.7 hours of video instead of 38 hours at 720p. Download such a video in its original size, 1440p or 1080p; the 720p version has lost the data. YouTube accepts 12 hours of video at most, and `encode` warns when it takes longer.

### Straight to and from YouTube

```sh
./file2video youtube connect                                     # once: shows the steps, and logs in
./file2video encode notes.zip notes.mp4 --youtube                # uploads while it makes the video
./file2video decode "https://youtu.be/<id>" notes.zip            # downloads and restores
```

**The first time.** YouTube only takes videos from programs that are registered at Google. Everybody makes their own registration, once: it is free, needs no credit card and takes a few minutes. The window shows these steps one by one (*Set up YouTube*), with a button for every page; `youtube connect` prints them. Use the Google account of your YouTube channel in every step.

1. [Make a YouTube channel](https://www.youtube.com/create_channel), if you do not have one. Any name is good. YouTube has no way for a program to do this for you. If you forget it, file2video opens the page when it needs the channel, waits until it is there, and goes on by itself.
2. [Confirm your phone number](https://www.youtube.com/verify). Without that, YouTube refuses every video of more than 15 minutes, and most videos of file2video are longer. You choose a text message or a call, and type the code that you get. The window helps with this, and keeps asking until you say that it is done.
3. [Register file2video](https://console.cloud.google.com/auth/overview/personal?clientType=desktop): choose *Desktop app*, press *Continue*, and then *Download JSON*. Google only shows that file once.
4. [Turn on YouTube](https://console.cloud.google.com/apis/library/youtube.googleapis.com): press *Enable*, for the project of step 3.
5. Press *Connect YouTube* in the window, or run `youtube connect`, and log in with the same account. To use another browser than the one that opens, press *Copy the login link instead* (or add `--no-browser`) and paste the link there, on the same computer. file2video finds the file in your Downloads folder by itself; otherwise drop it on the window, or use `--client <FILE>`.

file2video then checks at once whether your account is ready, and says what is missing. When YouTube gives no useful answer within about 15 seconds, it goes on without. What it does not notice then, the first upload tells before the video is made. The check puts no video on your channel. Step 3 uses the "Personal mode" of Google: only you can use the registration, and nobody has to review it. You can also make a normal *Desktop app* client in the [Google Cloud Console](https://console.cloud.google.com/auth/clients), for example in a project that you already have. Then press *Publish app* under *Audience*, because Google otherwise ends the login after 7 days, and go on with *Advanced* when Google says that it has not verified the app.

Google allows about 100 uploads per day for your registration, and YouTube has its own daily limit for a channel. A video counts as one upload, however large it is. When a limit is reached, the video is still made and stays on your computer: send it later with the button *Upload to YouTube*, or with [`upload`](#upload-video).

**Uploading.** `--youtube` works for grey videos and with `--stealth`, and turns on `--online` and `--split youtube`. The upload runs next to the making of the video, so together they take about as long as the slower of the two. The end of the video is only sent after the whole video is ready (and checked, with `--verify`): when something fails before that, or when you stop, no video appears on your channel. YouTube Studio can still show its name with "processing will begin shortly"; you can delete that there. The video also stays on your computer.

- Who can see it: `--youtube` (or `--youtube=unlisted`) for people with the link, `--youtube=private` for only you, `--youtube=public` for everybody. A private video cannot be restored from its link. When YouTube itself chooses something else, file2video says so.
- file2video only asks for permission to upload videos. It cannot see or remove what is on your channel. The permission stays on your computer, in a file that only you can read (on Windows, in your own `AppData`); `youtube disconnect` takes it back and forgets which videos you uploaded, and only keeps your registration for the next time. Your password never comes near file2video, because you log in at Google.
- After a problem with the connection, the upload goes on where it was. Run the same command again to continue a file in several videos: what is on YouTube already is not uploaded twice, unless you connected an account again in the meantime: that can be another one.
- [`upload`](#upload-video) sends a video that you made before.
- When your account cannot upload yet, for example without a channel, file2video says so before it makes the video.

**Restoring.** Give the link instead of a video to `decode`, `verify` or `open`; give the links of all videos when the file was spread over several. YouTube first shows a new video in low quality, which is not enough, and can take hours for the full quality of a long video. It does that by itself: you can turn off your computer after the upload. file2video looks whether YouTube is ready. If not, it says so, shows an estimate of the time that is left, and starts the download by itself when the full quality is there.

- YouTube does not tell how far it is, or how large the original was. Every picture of a video for websites says that, and file2video can usually read it in the small versions too. The time is estimated from the length and the size of the video and from earlier waits, so it can be wrong. When YouTube still has no larger version after three times the longest estimate (and at least two hours), file2video tries the one that is there.
- *Do not wait* in the window, or `--no-wait`, downloads the version that is there now.
- YouTube has no official way to download. file2video uses [yt-dlp](https://github.com/yt-dlp/yt-dlp), which needs [Deno](https://deno.com). The first time, it gets both from their official releases on GitHub, about 80 MB together, checks their SHA-256, and keeps them in its cache folder. It keeps yt-dlp up to date, because YouTube changes often.
- The downloaded video is put next to the result, and removed when the file is back. After a wrong password or another failure it stays, so that the next try needs no download.

**Before you rely on it:** YouTube's terms do not allow downloading in other ways than its own buttons, and it can refuse or remove videos like these. Restore a file from its link once before you delete the original, and do not let YouTube be the only place.

### Other websites

```sh
./file2video odysee connect                              # once: logs in with a link in an email
./file2video encode notes.zip notes.mp4 --odysee         # makes the video, uploads it and gives the link
./file2video encode notes.zip notes.mp4 --vk             # the same for VK Video, after "vk connect"
./file2video encode notes.zip notes.mp4 --rumble         # the same for Rumble, after "rumble connect"
./file2video encode notes.zip notes.mp4 --site rutube    # makes a video for Rutube, which you upload yourself
./file2video decode https://rumble.com/v1abcd-notes.html notes.zip
```

**Several websites at once.** All these options work together, and with `--youtube`:

```sh
./file2video encode notes.zip notes.mp4 --youtube --odysee --rumble --site rutube
./file2video upload notes.mp4 --to youtube,odysee,rumble=public        # a video that is ready
```

- There is one video for all of them, so it follows the strictest: it is as long and as large as all of them accept, and as soon as one of them compresses videos, it is an `--online` video. For Odysee alone it would be much smaller. Give two commands when that matters.
- The uploads run at the same time, YouTube already while the video is being made. Together they share your internet connection.
- All accounts are checked first. After that, a website that refuses the video does not stop the others: you get the links of those that worked, and for the rest a command to try only that website again. The same `encode` command would upload everything again.
- A file in several videos can be restored with the links of all its videos on one of these websites.

| | Uploading | Keeps the video as it is | At most, per video | Restoring from a link |
| --- | --- | --- | --- | --- |
| [Odysee](https://odysee.com) | by file2video | **yes** | 16 GB | yes |
| [Rumble](https://rumble.com) | by file2video with a key that Rumble gives, or yourself | no | 15 GB, 4 hours | yes |
| [VK Video](https://vkvideo.ru) | by file2video, or yourself | no | 256 GB, 12 hours | yes, sometimes with your login |
| [Rutube](https://rutube.ru) | yourself | no | 25 GB, 5 hours | yes, after somebody there approved the video |
| [Bilibili](https://www.bilibili.com) | yourself | no | 8 GB, 10 hours | with your login, after somebody there approved the video |
| [Niconico](https://www.nicovideo.jp) | yourself | no | 6 GB, 6 hours | yes, sometimes with your login |

file2video keeps its videos below these limits and spreads a larger file over several. Rumble and VK Video do not write down how long a video can be; the numbers here are careful guesses. Limits change: when a website refuses a video, choose a smaller `--split`, such as `--split 1GB`.

**Not tested with real accounts.** The uploads were built from the source code of Odysee, the description of the API of VK, and what is public about that of Rumble. They were tested against imitations of these websites. That Odysee keeps the video was checked with a video of somebody else: the download had the SHA-384 that Odysee registered at the upload. Whether the other websites leave enough of a video was only measured with FFmpeg (below). So upload a small file and restore it from its link before you trust a website with something.

**Odysee** is the best fit: you get back exactly the video that you uploaded, so the normal small and fast kinds work, compact and `--stealth-dense` too.

- You need an account with a channel, both free: [make an account](https://odysee.com/$/signup), then [a channel](https://odysee.com/$/channel/new). `odysee connect` asks for your email address, and Odysee sends you a link to press. file2video never sees your password. The login stays on your computer, in a file that only you can read, until `odysee disconnect`.
- **An upload cannot be taken back completely.** Odysee writes the name, the size and the hash of every video on a public blockchain, for ever. An unlisted video gets a meaningless name there, but its data can still be found by who looks for it. So use a password for anything private.
- Odysee takes a tiny deposit from the credits of your account for every video (0.001 LBC). When they run out, file2video says so.
- After a problem with the connection, the upload goes on where it was. Unlike with YouTube, the upload starts when the video is ready, and an upload that stopped with the program starts again.

#### VK Video

VK only takes videos from programs that are registered there. As with Google, everybody makes their own registration, once and for free. The window shows these steps when you choose VK Video:

1. [Make an app](https://dev.vk.com/ru/admin/create-app) of the kind "Standalone". Any name is good. VK shows its number (ID).
2. Press *Log in at VK* in the window, or run `file2video vk connect --app <NUMBER>`. Your browser shows a page of VK; allow it.
3. An empty page comes. Copy its whole address, and paste it in file2video. That address is like a password, so do not give it to others.

- It is not certain that VK gives every new app the permission for videos. `vk connect` checks that at once, before you make a video. When VK says no, use `--site vk` and upload the video yourself.
- `--vk` is for people with the link, and `--vk=public` for everybody. A video for people with the link is called "Video" at VK, without the name of your file.
- The permission stays on your computer, in a file that only you can read, until `vk disconnect`.

#### Rumble

Rumble has an official way to upload, but gives the key for it by hand, and may refuse.

1. Send an email to `bd@rumble.com` from the address of your Rumble account, and ask for an access token for the [upload API](https://player.rumble.com/developers/Rumble-Upload-API.html).
2. Paste the key in the window, or run `file2video rumble connect`. When you have several channels, add `--channel <NUMBER>`. Only the first upload shows whether Rumble accepts the key.

- **Everybody can see a video that a program uploads to Rumble.** So use a password. For a video that is only for people with the link, use `--site rumble` and upload it yourself: the website has the choice "Unlisted".
- file2video chooses the license "not for sale".

Both websites want the whole video at once. When the connection breaks halfway, the upload starts again. When it breaks at the very end, file2video stops, because the video may already be there: look at your videos on the website first. The window asks whether it is there, and only then lets you upload it again.

**The other websites** have no way to upload for a program like this one: Bilibili only gives access to Chinese companies, and Rutube and Niconico to nobody. So file2video makes the right video and shows the page where you upload it. Give the link of the video to `decode` later.

- Choose "unlisted" or "everybody with the link" at the website, not "private".
- People at Rutube and Bilibili look at every video before others can see it, and they may refuse grey noise. `--stealth` with a real video has a better chance, but nothing is certain.
- Some websites show the full quality only to people who are logged in. Log in with your browser and name it: `--login-from firefox`. yt-dlp then reads the login from that browser and uses it at that website. On Windows this often fails with Chrome and Edge, which lock their logins; Firefox works.
- These websites show at most 1080p to most people, so the videos are not made larger than that.

**Do not use `--online` for a video that no website compresses.** Without it, the same file takes 1.02x its size, or about 1.07x with `--stealth-dense`, and is ready many times sooner.

**What it survives.** Tested with FFmpeg on 720p videos, with and without a background. Everything in this table came back without a single wrong byte:

| Compressed again as | |
| --- | --- |
| H.264 in one size | 1 Mbit/s and 0.7 Mbit/s |
| VP9 (WebM) and AV1 | lowest useful quality (CRF 58 and 60) |
| Scaled to 480p, then restored | 0.6 Mbit/s |
| Scaled to 360p, then restored | 0.4 Mbit/s |
| Scaled up to 1080p | 2 Mbit/s |
| Other frame rates (15, 25 and 60 fps), missing frames | yes |
| Other brightness and contrast | yes |

At 0.5 Mbit/s for 720p the data is lost. A user also tried it with YouTube itself, in December 2026: 1 GB over a background, 3.7 hours at 3840×2160, came back from YouTube's 4K version (VP9, 14 Mbit/s) without a single wrong bit. YouTube may change what it does. For the [other websites](#other-websites), a 1080p video with 1.5 MB of random data was compressed with FFmpeg to H.264 (`veryfast`), as such websites do:

| Compressed again as | Grey | Over a background |
| --- | --- | --- |
| 1080p, 4 Mbit/s and 2 Mbit/s | came back | came back |
| 1080p, 1.2 Mbit/s | lost | came back |
| 720p, 2 Mbit/s and 1.2 Mbit/s | came back | came back |
| 720p, 0.8 Mbit/s | lost | came back |
| 480p, 1 Mbit/s | came back | came back |
| 480p, 0.6 Mbit/s | lost | came back |

 Cropping, rotating, borders, mirroring and filming a screen destroy the data.

**Restoring** a video of more than half a minute happens in sections of about 15 seconds, several at the same time, when the computer has the threads and the memory for it. A pattern stands still for several frames, so two of them are read first; where these are too damaged, file2video reads all frames. A video with very few keyframes is read from start to end. Measured with 4 threads on 4K videos that were compressed again: 1.4 to 2.1 times as fast as reading every frame in order. Reading fewer frames and working on several sections should help more with more threads, but that was not measured.

**How it works.** The pattern consists of the five longest waves in every 8×8 block, which are the last thing a video encoder throws away. It stands still for about a quarter of a second, or half a second over a background, and so does the background: a still picture costs a website almost no bits. The decoder adds up all frames of a picture and weighs every bit by how certain it is. An error-correcting code that doubles the data (LDPC, the kind that satellite TV uses) repairs about one wrong bit in ten, and Reed-Solomon guards the rest. Every picture has a number, so missing or repeated frames do no harm.

- `--stealth-intensity` is 40 by default here. Lower is harder to see and less robust.
- Very dark and very bright parts of the background become a little lighter and darker. The pattern needs that room, and it makes the video a fifth smaller.
- The size of the video becomes the nearest one that websites use, such as 1920×1080 or 1280×720, or a larger one for long videos; `--width` and `--height` choose another one. When a website changes such an unusual size, `decode` needs the same `--width` and `--height`. The smallest is 640×360.
- Without a background, file2video writes the whole video itself: a second of video takes about 15 milliseconds. `--crf`, `--preset` or a `--gpu` select a normal video encoder, which needs several times as many bits and far more time.
- With a background, the default is VP9 as well (see [VP9 or H.264](#vp9-or-h264)). With `--h264`, x264 encodes every picture once, and file2video adds the frames in which nothing changes; `--optimise fastest` saves some more time there and makes the video about a third larger.
- A background that is shorter than the video is read and encoded only once. The copies of it can end a fraction of a second early, so that picture and sound stay together. With `--online` the sound gets 64 kbit/s, because it takes as long as the video.
- A site that does not accept VP9 in an MP4 file may accept the video that `--h264` makes.
- `--stealth-dense`, `--stealth-block`, `--stealth-gaps`, `--chroma` and `--intra` do not apply.

## Stealth mode

With `--stealth <VIDEO>`, `encode` does not store cells at all. Instead it hides the file as a faint, semi-transparent data layer over a background video you provide (for example gameplay footage). To a viewer the result looks like the original footage with a light digital-noise filter:

```sh
./file2video encode backup.zip hidden.mp4 --stealth gameplay.mp4 --password s3cret
./file2video decode hidden.mp4 backup.zip --password s3cret   # no gameplay.mp4 needed
```

How it works:

- The data layer only touches the **brightness (Y) channel**; the colours (U/V) of the background stay untouched. The frame is divided into rows of block pairs (4×4 pixels each when `--stealth-block` is not given); each pair stores a **symbol** — two bits (four levels) by default, four bits (sixteen levels) with `--stealth-dense --stealth-block 4` — by shifting the pair's mean luma into one of evenly spaced levels spanning ±`--stealth-intensity` around the pair's own mean. Base values are clamped to 30–225, each block's pixel sum is met exactly, and the shift is applied around the pair's mean, so the symbols survive strong background gradients and re-encoding.
- The layer's `--stealth-intensity` (default 25 luma levels) is the visibility/robustness dial: the level spacing is `2 × intensity / (levels − 1)` brightness units, so a higher intensity makes encoding more visible but resists aggressive platform re-encoding far better. The decoder **measures** the intensity from the anchor contrast, so encoded and decoded intensity never need to match by hand.
- Video encoding also shrinks the pattern by a few percent. The decoder estimates that loss per frame, and when Reed-Solomon cannot repair a codeword it reads the same pixels again with other thresholds and with the runner-up values of the least certain bytes. This also recovers many videos from older versions that used to fail.
- A checkerboard anchor pattern along the frame edges lets the decoder align the grid.
- The background video is looped (`-stream_loop -1`) for both picture and audio as long as data remains, and its audio is muxed into the output (as AAC 192 kbit/s) so the result looks and sounds like the original footage; `-shortest` ends the video with the last data frame. Pass `--stealth-no-audio` (or `stealth_no_audio = on` in the config file) to drop the audio and shave a few percent off the MP4.
- Decoding is **blind**: `decode` detects a stealth video automatically (it first tries the normal format, then falls back to the stealth decoder), aligns on the anchors, and reads each pair by quantising the first block's mean luma minus the second's into the nearest of the modulation levels. The stealth block size, the layer depth (default or dense) and the intensity are all detected automatically — no decoder-side flag is needed. You never need the background video again.
- Videos encoded before the density increase (one bit per pair) still restore: the decoder probes the old binary layer beside the current one.
- Block pairs default to 64 Reed-Solomon parity symbols per codeword (25% redundancy). The default CRF is 18, or lower when the layer needs it: 12 for sixteen levels, 15 with intensity 40 and 16 with intensity 50, minus 3 with `--intra` and minus 5 with `--stealth-block 2`. An explicit `--crf` (or `crf` in the config file) always wins, with a warning when it is above the measured safe value. Measured sandbox round trips showed the older 96-symbol default never rescued a re-encoded dense layer but cost ~25% more frames and output size. Raise `--ecc-symbols` yourself (up to 127) if you accept the size for extra margin.
- Dimensions default to the background video's resolution rounded down to a multiple of the block size; `--width`, `--height`, `--fps`, `--crf`, `--preset`, `--ecc-symbols`, `--intra` and their config-file equivalents override the defaults as usual.

Speed: every block pair carries two bits, so the block size directly sets the throughput. Capacities of all layers at 1920×1080 and 30 fps:

| Layer | Bytes/frame | Playback throughput | Video duration for 1 GiB |
| --- | --- | --- | --- |
| Robust layer (default) | 36,450 | 1.09 MB/s | ~16 minutes |
| Block pairs, 4 | 15,892 | 0.48 MB/s | ~38 minutes |
| `--stealth-dense` (intensity 19 and up) | 409,050 | 12 MB/s | ~1.5 minutes |
| Block pairs, 6 | 6,996 | 0.21 MB/s | ~1.4 hours |
| Block pairs, 2 (does not survive re-encoding) | 64,186 | 1.93 MB/s | ~9 minutes |

Output size of block pairs: the encoder has to approximate a pattern of near-random noise in every frame, so the MP4 is often over 10 times the size of the file. Measured with the older dense block pairs (`--stealth-dense --stealth-block 4`) at 720p, intensity 50, 1 MiB payload, x264 ultrafast:

| Settings | MP4 size relative to payload |
| --- | --- |
| CRF 16, 64 parity (the default for this layer) | ~6x |
| CRF 18, 96 parity (the old default) | ~7x |
| CRF 22 or higher at dense intensity 25–50 | restore **fails** — do not use |

If you do not need camouflage, a regular video is only 1.02x the size of the file; if the MP4 must stay small, avoid raising `--stealth-intensity` (50 ≈ +15% over 25) and keep `--ecc-symbols` at 64.

Other levers, measured on a 1278×720 CPU-only encode of 5 MiB (your numbers vary by machine — the GPU encoder is otherwise idle and leaves the CPU to the error correction):

- `--preset veryfast` measured 1.35x the wall clock of the default `faster`, `--preset ultrafast` 2.8x. A faster preset means less compression, so the MP4 grows (about +18% for `veryfast`, +90% for `ultrafast`); the data layer itself survives more easily at higher bitrates.
- A larger `--width`/`--height` does **not** speed a stealth encode up (the pipeline is pixel-bound; upscaling a 720p background to 1080p measured the same wall time for 2.25x the payload). Use it when you want a shorter video, not when you want speed.
- `--fps` does not change encode or decode time either; it only shortens the video's playback duration (the same 593 frames at 60 fps last half as long and look even more like regular footage).
- `--optimise fastest` measures which preset or GPU encoder is quickest for your background on this machine; `--optimise smallest` finds the one with the smallest MP4.

About the look of block pairs: a frame shows faint vertical striping at the block-pair pitch. That striping **is** the data layer — every block pair forms one slab of the pattern, brighter/darker according to its symbol; the slabs that look untouched sit on the middle modulation levels, which legitimately preserve the background. 

### Backgrounds that come with the program

Nobody needs a video of their own: `--stealth fire`, `rain`, `snow` and `aurora` (northern lights) are 12 seconds of 1080p that repeat without a visible seam. In the window they are buttons below the background.

```sh
./file2video encode photos evening.mp4 --stealth fire
```

file2video draws them itself, so they are not from somebody else, and the program stays small. That happens the first time only and takes 4 to 15 seconds; the result (3 to 8 MB) stays in the cache folder. Fire and rain also have sound. When there is a file called `fire`, that file is used.

### Choosing the settings

Example: a video that has the best chance on a site with a low bitrate:

```sh
./file2video encode backup.zip hidden.mp4 --stealth gameplay.mp4 --stealth-intensity 50 --fps 5 --password s3cret
```

Rules of thumb:

- The video stays as it is (a disk, a USB stick, a file transfer): use `--stealth-dense`.
- The video goes to YouTube, a chat app or another site: use [`--online`](#videos-for-youtube-and-other-sites). Try a small file first.
- The video is compressed again at good quality: leave `--stealth-dense` off and raise the intensity.
- The layer's visibility is proportional to the intensity; some visible fine noise over the footage is expected and harmless at higher settings.

Limitations:

- A `--chroma` request (explicit flag or config default) is ignored with a warning: the chroma planes carry the background colours. An `--optimise` target (explicit flag or config default) does apply: see [Calibration and automatic optimisation](#calibration-and-automatic-optimisation).
- `estimate` and `benchmark` have no stealth support; use them in normal mode only.
- The 8-byte sync marker and the transport header are outside the Reed-Solomon protection. The decoder tolerates damage there, because the first codeword repeats every length with error correction. Only when the anchors or that codeword are damaged beyond repair, decoding stops.
- Capacity per frame is much lower than the cell format (a robust 1920×1080 frame holds ~36 KB instead of ~130 KB; the dense layer does not have this limit), so the same file takes far more playback duration in stealth mode — this mode trades capacity for invisibility.

### `decode <INPUT>... <OUTPUT>`

Recovers the original file from the video, or from a link to a video on [YouTube](#straight-to-and-from-youtube) or [another website](#other-websites). The resolution, block size, cell depth and whether data was stored in the color planes are detected automatically. Cells, the [stealth layers](#stealth-mode) and [videos for websites](#videos-for-youtube-and-other-sites) are also detected automatically, one after the other. The video may be an MP4, MOV, MKV or WebM file.

- If `OUTPUT` is an existing directory, the file is restored there under its original name.
- If `OUTPUT` is a file path, the file is written to that name. With `--restore-name` the original name is used instead, in the directory that contains `OUTPUT`.
- Existing files are never overwritten.
- The result appears at its final path only after the AES-GCM tag and SHA-256 hash have been verified. On failure, the temporary file is removed.
- A stored filename that is unsafe to restore (path separators, Windows device names, control characters and similar) is rejected; give an explicit output file name instead.

| Option | Description |
| --- | --- |
| `--only <PATH>` | Of a video with several files, restore only this file or folder. Can be given more than once. A single file is restored as just that file. See [Folders and several files](#folders-and-several-files). |
| `--restore-name` | Use the stored filename, in the directory that contains `OUTPUT`. |
| `--width`, `--height` | Override resolution detection (both required together). |
| `--block-size` | Override block-size detection. |
| `--login-from <BROWSER>` | For a link: use your login in this browser (`firefox`, `chrome`, `edge`, `brave`, `chromium`, `opera`, `safari` or `vivaldi`). See [Other websites](#other-websites). Also for `verify` and `open`. |
| `--no-wait` | For a YouTube link: download what is there now, also when YouTube is still working on the video. Smaller versions have often lost the file. Also for `verify` and `open`. |

### `upload <VIDEO>...`

Puts videos on your YouTube channel that `encode --online` made before, and prints their links. `--privacy` is `unlisted` (the default), `private` or `public`. It refuses compact videos, cells and `--stealth-dense`, which YouTube would destroy, and warns about other stealth videos, which only survive a little compression. See [Straight to and from YouTube](#straight-to-and-from-youtube).

With `--to odysee`, `--to vk` or `--to rumble`, they go to your account there, and with a comma to several websites at the same time: `--to youtube,odysee`. `--to odysee=public` is a `--privacy` for only that website. Odysee takes every kind of video. None of these has `private`, and Rumble needs `--privacy public`. See [Other websites](#other-websites).

### `odysee connect`, `odysee disconnect` and `odysee status`

Connects file2video to your Odysee account with a link in an email, forgets the login, or says which channel gets the videos. `--email <ADDRESS>` answers the question for the address, and `--channel <NAME>` chooses between several channels. See [Other websites](#other-websites).

### `vk connect`, `vk disconnect` and `vk status`

Connects file2video to your VK account, forgets it on this computer, or says whether it still works. `--app <NUMBER>` is the number of [your own app at VK](#vk-video), only needed the first time.

### `rumble connect`, `rumble disconnect` and `rumble status`

Remembers the [key that Rumble gave you](#rumble), forgets it, or says whether there is one. `--channel <NUMBER>` chooses between several channels.

### `youtube connect`, `youtube disconnect` and `youtube status`

Connects file2video to your YouTube account, takes that permission back, or says whether there is one. The first time, `connect` shows [how to register at Google](#straight-to-and-from-youtube), and takes the file that comes out of that from your Downloads folder or from `--client <FILE>`. `--no-browser` only shows the link to log in, for the browser that you choose.

### `open <INPUT>...`

Shows the files of a video, read-only, until you press Enter: `file2video open photos.mp4`. It prints where they are.

| System | What you get | Extra software |
| --- | --- | --- |
| Windows | A drive letter, such as `Z:`, in Explorer | None |
| Linux and macOS | A folder | None; a real disk would need FUSE (on macOS: macFUSE) and could not do more |

The files are unpacked and checked first, in a folder in the cache that only you (and on Windows also the system and administrators) can open. `open` also refuses a disk that does not keep other users out, like most USB sticks. On Linux and macOS, `open` refuses a cache that you do not own or that others can change; the folders above it are up to you. On Windows it does not look at the rights: the cache is normally in your own `AppData\Local`, so if you or your system chose another place, make sure that only you can read and change it. So opening takes as long as restoring, and the files need that space in the meantime. file2video removes them when you close it. That can fail, for example on Windows while another program still has one of the files open: then file2video warns, and the files stay. Close those programs; file2video tries again the next time you use `open` or start the window (on Windows with your own `FILE2VIDEO_CACHE`, only when you open a video), also after a crash or a power cut. Removed files can sometimes be recovered from a disk, so keep this in mind for secret files on a disk without encryption.

### `verify <INPUT>...`

Reads one or more videos completely, checks them like `decode` does, and writes nothing. With `--original <PATH>` it also compares every byte with that file or folder.

### `info <INPUT>`

Shows what kind of video it is, how it is protected, and whether it has a password. The name and the size of the file, and the list of files when there are several, are visible when there is no password or when you give it. Only the start of the video is read, so this says nothing about damage; use `verify` for that.

### `view <INPUT> [PATH]`

Writes one file from a video to the standard output, without restoring it: `file2video view photos.mp4 notes/list.txt`. The path is only needed when the video has several files. Nothing comes out before the whole video was checked, so the file has to fit in memory and can be at most 64 MB.

### `search <INPUT> <TEXT>`

Finds text in the names and in the plain text files of a video, without restoring them, and prints `path:line: text`. Upper and lower case are the same. Binary files such as PDF and Word documents are only found by their name, and at most 1000 places are shown. With `--json` the answer has `matches` with `path`, `line` (0 for a name) and `text`.

### `estimate <INPUT>...`

Prints the exact encrypted size, frame count and playback duration for a file, without writing any video. It accepts the same video options as `encode`, plus `--optimise`: with a fresh calibration it also prints which backend and frame mode an optimised encode would use on this machine. It never benchmarks and cannot predict the MP4 file size or the encoding time.

### `drivers`

Checks whether every GPU can encode and offers to install the driver it needs. See [GPU drivers](#gpu-drivers).

### Options for all commands

| Option | Description |
| --- | --- |
| `--ffmpeg <PATH>` | FFmpeg executable (default: the [built-in one](#built-in-ffmpeg), otherwise from `PATH`, auto-downloaded when missing). |
| `--no-download` | Never download FFmpeg or look for drivers; use what is already on the system. `drivers` then only tells whether the GPU works. |
| `--log`, `--log=<PATH>` | Also write everything to a text file: all messages, the FFmpeg commands and their errors, and the driver checks. For `--online` videos and stealth videos in VP9 it also has the time that each step took, and restoring an `--online` video adds how many bits a website damaged. Default: `file2video-log.txt` in the working directory. New runs are added at the end. Passwords are never logged, file names are. |
| `--ffprobe <PATH>` | ffprobe executable (default: next to FFmpeg, else `PATH`). |
| `--gpu <MODE>` | Hardware encoder for `encode`: `auto` (default), `off`, `amf`, `nvenc`, `qsv`, `vaapi`, `video-toolbox`. See [GPU acceleration](#gpu-acceleration). |
| `--threads <N>` | Thread limit for the Rust error-correction pool and for FFmpeg (default: `0` = automatic). |
| `--gentle` | Leave most of the computer to other programs: half of the processor threads (unless `--threads` is given) and the lowest priority, also for FFmpeg. |
| `--json` | Write the result as one JSON object to the standard output, for scripts. See [Use in scripts](#use-in-scripts). |
| `--config <PATH>` | Configuration file with extra defaults; default: `file2video.conf` in the working directory when it exists. See [Configuration file](#configuration-file). |
| `--calibration <PATH>` | Calibration database; default `file2video-calibration.conf` in the working directory. See [Calibration and automatic optimisation](#calibration-and-automatic-optimisation). |

### Use in scripts

With `--json`, the standard output has exactly one line with one JSON object, also after a failure. Only a command line with a mistake in it gives no JSON: that is explained on the standard error, with exit code 2. Messages and progress still go to the standard error, and the exit code is 0 only when `ok` is true.

```sh
./file2video encode photos photos.mp4 --no-password --verify --json 2>/dev/null
```

```json
{"ok":true,"input":3900231,"kind":"compact, the bytes are the pixels","videos":[{"path":"photos.mp4","size":4053092,"input":3900231,"checked":true,"frames":41,"codec":"h264","seconds":1.3666666666666667}]}
```

| Command | Fields next to `ok` (or `error`, a text) |
| --- | --- |
| `encode` | `input` (bytes), `videos` with `path`, `size`, `input`, `checked`, `frames`, `codec`, `seconds`; only `path` and `moved` for one that was made earlier and that you moved (`--missing moved`) |
| `decode` | `files` with `path`, `folder` and, for a file, `size` |
| `verify` | `videos` with `path`, `healthy` and, when it is not, `error` |
| `info` | `kind`, `password` and, when they are readable, `name`, `size`, `files` with `path`, `size`, `folder`; for one of several videos also `part`, `parts` and `total` |
| `estimate` | `input`, `frames`, `seconds` and, for a regular video, `video` (bytes) |

Later versions can add fields. Give the password with `--password-file`, because nobody is there to type it.

## Configuration file

Most settings become defaults in an optional configuration file instead of long command lines. `file2video` automatically loads `file2video.conf` from the working directory when it exists; `--config <PATH>` loads an explicit file instead (a missing explicit file is an error; a missing default file is fine).

Values in the file are defaults: every command-line flag you pass overrides it. Unknown values are rejected with the file name and line number, so mistakes are easy to find.

Don't want to edit text files? The [config generator](https://vulcanosoftware.github.io/file2video/) builds this file in your browser — pick your values, copy the result, done. Its **command builder** tab goes one step further: a robustness slider, every CLI flag as a form control with automatic incompatibility handling, and a client-side estimator that computes exact frame counts, playback duration and a measured-size-based MP4 size estimate from a source file and background video you pick locally (no uploads).

Maintainers: the page deploys automatically on every push to `main` that touches `docs/` ([pages.yml](.github/workflows/pages.yml)). GitHub does not let the workflow's own token create a Pages site, so before the first deploy, enable Pages once: **Settings → Pages → Build and deployment → Source: GitHub Actions**, then re-run the workflow from the Actions tab.

| Key | Values (default) | Description |
| --- | --- | --- |
| `width`, `height` | even numbers ≤ 8192 (1920, 1080) | Storage grid. |
| `block_size` | `8`, `10`, `12`, `16`, `20` (8) | Pixels per data cell. |
| `fps` | 1–60 (30) | Playback speed. |
| `compress` | `light`, `medium`, `high` | Compression profile (sets preset + parity like `--compress`). |
| `crf` | 0–51 (8) | x264 quality. |
| `preset` | `ultrafast` … `veryslow` (`faster`) | Speed/size preset. |
| `chroma` | `on`/`off` (off) | Also store data in the color planes. Accepts `on`/`yes`/`true`/`1` and `off`/`no`/`false`/`0`. |
| `intra` | `on`/`off` (off) | All-intra frames. |
| `ecc_symbols` | 1–127 (4; see [`--ecc-symbols`](#encode-input-output) for other kinds of video) | Reed-Solomon parity per codeword. |
| `pbkdf2_iterations` | 1–10,000,000 (none) | Use PBKDF2-HMAC-SHA256 with this work factor instead of Argon2id. |
| `threads` | 0–256 (0) | Thread limit; 0 = automatic. |
| `gpu` | `auto`, `off`, `amf`, `nvenc`, `qsv`, `vaapi`, `video-toolbox` (auto) | Hardware encoder choice. |
| `optimise` | `off`, `smallest`, `fastest`, `balanced` (off) | Use the saved calibration, see above. |
| `stealth_intensity` | 5–50 (25) | Stealth mode only: the data layer's outer luma level, see [Stealth mode](#stealth-mode). |
| `stealth_block` | even 2–16 (4) | Stealth mode only: modulation block size in pixels. |
| `stealth_dense` | `on`/`off` (off) | Stealth mode only: the [dense layer](#the-dense-layer). |
| `cells` | `on`/`off` (off) | Store cells that a video encoder compresses, like `--cells`. |
| `online` | `on`/`off` (off) | Make videos that survive YouTube and other sites, like `--online`. |
| `h264` | `on`/`off` (off) | With `online` or stealth mode: make H.264 instead of VP9, like `--h264`. |
| `stealth_gaps` | `on`/`off` (off) | With `stealth_dense` and `h264`: leave every eighth frame without data, for a smaller video that flickers. |
| `stealth_no_audio` | `on`/`off` (off) | Stealth mode only: leave the background's audio out of the output instead of muxing it as AAC. |

Example:

```ini
# file2video.conf
optimise = balanced
fps = 30
ecc_symbols = 32
gpu = auto
# pbkdf2_iterations = 600000   # instead of Argon2id
# chroma = on
# intra = off
# stealth_intensity = 40
# stealth_dense = on
# stealth_gaps = off
# h264 = off
# photos = off
# stealth_no_audio = off
```

The calibration database has its own file, `file2video-calibration.conf`, also in the working directory by default; move it with `--calibration <PATH>`. Neither file contains secrets.

*Note on encryption:* encoding is password-protected by default (AES-256-GCM + Argon2id) because the videos may end up on platforms such as YouTube (made with [`--online`](#videos-for-youtube-and-other-sites)). Pass `--no-password` to store the file unencrypted (SHA-256 integrity check only); there is deliberately no `password =` value in the configuration file, so passwords never end up on disk by accident. `pbkdf2_iterations` replaces Argon2id by PBKDF2 with that many iterations. Everything else in the configuration file is optional.

## Diagnostics

`encode` and `decode` print a diagnostics block to stderr before starting:

```text
System: windows x86_64 | AMD Ryzen 5 230 (16 threads) | 15.8 GB
GPU: AMD Radeon 760M (driver 32.0.11021.2)
FFmpeg: ffmpeg version N-118233-g... | hardware encoders: ["h264_amf", "h264_nvenc", "h264_qsv"]
```

Virtual adapters are filtered from this list: mirrored USB displays, remote-desktop mirrors, and hypervisor graphics never appear as "GPU" (and never influence calibration or encoding).

During long runs, progress lines show frames, percentage, speed in frames, megabytes and megabits per second, elapsed time and ETA:

```text
Encode: 90000/353959 frames (25.4%) | 1343 fps | 21.3 MB/s (178.7 Mbit/s) | elapsed 1m07s | eta 3m18s
```

The speed is that of your file, without error correction. Encoding also shows how large the video is so far.

`encode` and `decode` also show everything they know about the job, in groups: your file, the new video, the background video, the encryption and error correction, the computer and the result. This is a part of it:

```text
Your file:
  Name: notes.zip
  Size: 293.0 KB (300,000 bytes)
  Stored as: the file itself, without compression
New video:
  Kind: stealth for websites, intensity 40, a new pattern every 14 frames
  Picture: 1280x720, 30 fps
  Frames: 1,120
  Length: 37.3s
Computer:
  Runs on: CPU, Intel(R) Xeon(R) Processor @ 2.10GHz, 4 threads (needs no GPU driver)
  Encoder: libvpx-vp9 for the background, built in for the data
Result:
  Time: 6.1 s
  Average speed: 48.0 KB/s (0.4 Mbit/s), 191 fps, 6.4x real time
```

Restoring shows how damaged the video was and how much of that can be repaired, also when it is too much:

```text
Damage and repairs:
  Damage: 0.07% of the bits were wrong, 0.55% in the worst part; up to about 8% can be repaired
  Repairs: no errors in 1,257 blocks
```

The window shows the same groups. While it works, it also has the numbers of that moment, such as the current speed and the expected size of the video, and those of the upload to YouTube. *Copy all details* copies everything as text when the job is done.

With a GPU encoder there is also a `Driver:` line with the name and version of the driver. Restoring always uses FFmpeg's software decoder on the CPU, so it needs no GPU driver.

If FFmpeg dies in the middle of an encode instead of cleanly failing (for example a broken-pipe message), the error now carries the last lines of FFmpeg's own stderr (`FFmpeg reported: …`), so the real cause is visible without rerunning with `FILE2VIDEO_DEBUG=1`.

Set `FILE2VIDEO_DEBUG=1` to also print the exact FFmpeg command used for each GPU trial encode, which is useful when reporting a problem.

## Passwords

`encode` asks for a password and a confirmation; `decode` asks once. For scripts, use `--password-file <FILE>`: a UTF-8 text file of at most 64 KiB, of which one trailing newline is ignored. `--password <TEXT>` also works but can leak through shell history and process lists. The two options cannot be combined, and an empty password is rejected.

Encryption is the default, but encoding stores the file in the clear when you pass `--no-password`: the video then keeps only a SHA-256 integrity check, so a damaged video is still detected, while anyone who downloads it can read the file. Videos encoded with `--no-password` never ask for a password on decode (passing one is harmless), and the decoder detects automatically whether a video needs one.

Passwords can only contain Latin-1 characters (for example ASCII and `é`). Other characters are rejected.

## Size, duration and disk space

- **How the bytes are stored:** H.264 has a kind of block that contains its pixels as they are (I_PCM). A regular video consists of only those, so every byte of the file is one byte of the picture. Nothing has to be compressed or guessed, and any program that plays H.264 can read it. file2video writes and reads that MP4 file itself, without FFmpeg.
- **Size and speed**, measured with 300 MB on four CPU cores without a password (40 MB for the cells):

  | | Video size | Encoding | Decoding |
  | --- | --- | --- | --- |
  | Regular video | 1.02x the file | 400 MB/s | 460 MB/s |
  | `--cells` (earlier versions) | 1.65x the file | 10 MB/s | 14 MB/s |

- **Compression:** when a sample shows that the file can become at least 3% smaller, it is compressed first: with Zstandard, or for files up to 32 MB in stealth and online videos with the best of LZMA (XZ) and PPMd, which is 6 to 20% smaller. That takes a temporary file in the output directory. Archives, photos and videos are stored as they are. `--cells` never compresses, because older versions could not read that.
- **Duration:** a frame is 256×256 pixels and carries about 96.7 KB of your file: 2.9 MB per second at 30 fps, so 1 GB takes 6 minutes. `estimate` tells the duration and the size.
- **Cells:** with `--cells` each pixel stores 4 bits (one of 16 brightness levels), so a frame carries about 28,600 bytes of your file. With `--chroma` the color planes carry data too: +50% per frame.
- **Older versions** of file2video cannot read a regular video of this version; use `--cells` for those. This version still reads all older videos.
- **File size limit:** one video holds just under 64 GiB (the AES-GCM limit). [`--split`](#several-videos-and-continuing-a-job) stores larger files in several videos.
- **Disk space:** a regular video is written directly. The other kinds stage the ciphertext in a temporary file in the output directory first; budget about the input size for that, plus the MP4 itself. `decode` stages the restored file in the output directory before publishing it. When there is clearly too little free space, the job stops before it starts.
- **Speed:** a regular video is mostly limited by the disk. With `--cells`, encoding uses a hardware GPU encoder when one is available (see [GPU acceleration](#gpu-acceleration)); otherwise x264 at the default `faster` preset dominates encoding time. `--preset veryfast` is even faster at the cost of a different size/quality trade-off; verify the result with a round trip. Error correction runs in parallel and uses AVX2 on x86-64 when available, with a portable fallback.

## GPU acceleration

The GPU is only used by the kinds of video that need an H.264 encoder. The pattern of a stealth video in VP9 is made by the processor. Measured with 4 threads, even a GPU that takes no time at all could make the default layer at most about twice as fast, `--stealth-dense` at most a fifth, and `--online` not at all, because FFmpeg makes the background in the meantime and the values still have to be written one after the other. With `--log`, the log says how much of the drawing is work that a GPU could do on your computer.

Regular videos, `--online`, and the dense and robust stealth layers need no GPU. For `--cells` and block pairs, `encode` uses the hardware H.264 encoder on your GPU by default. A small trial encode checks each candidate in order and the first working one is used; if none works, a notice is printed and the video is encoded on the CPU with `libx264` as before.

| System | Backends tried in order | Values for `--gpu` |
| --- | --- | --- |
| Windows | AMF (AMD), NVENC (NVIDIA), Quick Sync (Intel) | `amf`, `nvenc`, `qsv` |
| Linux | VA-API (the best GPU that works), NVENC, Quick Sync | `vaapi`, `nvenc`, `qsv` |
| macOS | VideoToolbox | `video-toolbox` |

- Hybrid laptops: the detected GPUs are ranked per backend (discrete before integrated — any NVIDIA card, Intel Arc, or an AMD Radeon RX model beats an iGPU), and the best one is tried first regardless of the platform default order.
- Virtual GPUs — mirrored USB displays (for example "USB Mobile Monitor Virtual Display"), remote-desktop/indirect adapters, the Microsoft Basic fallback driver, and hypervisor graphics (VMware, QXL, Virtio, Hyper-V) — are ignored: no backend can encode on them, so they never influence the choice and are filtered out of the diagnostics too.
- With `--optimise`, the measured calibration decides which backend wins on this machine instead of the trial order above; see [Calibration and automatic optimisation](#calibration-and-automatic-optimisation). Some combinations are broken in specific GPU drivers (for example the chroma modes of the AMF encoder on certain Adrenalin driver versions, which fail mid-encode); the benchmark marks those combinations as failed and `--optimise` never selects them.
- A GPU is never required: without a working hardware encoder, or with `--gpu off`, the video is encoded on the CPU with `libx264`. FFmpeg still needs `libx264` for that fallback path.
- A specific `--gpu` value forces that backend and fails if it is not available in your FFmpeg build or its trial encode fails.
- The GPU encoder is used for encoding only; decoding always runs on the CPU.
- Only real hardware encodes: when several GPUs are visible, the tool always picks the fastest one (discrete over integrated) rather than the first.
- `--crf` and `--preset` are translated per backend: constant QP on AMF and VA-API, `-cq` on NVENC, ICQ quality on Quick Sync, and a quality setting on VideoToolbox. The presets map to each encoder's speed levels.
- Verify the result (`encode --verify`), especially when you use non-default `--crf`, `--preset`, `--chroma`, `--intra` or `--compress` settings. Use `benchmark` to check which backend and modes actually work and how fast they are on your machine.
- Troubleshooting: when every backend fails, each one prints its FFmpeg trial error (for example `AMF_NO_DLL` means the AMD Adrenalin driver is missing or too old). Run `file2video drivers`, or use `--gpu off` to encode on the CPU without diagnostics.
- When a GPU fails in the middle of a video with `--gpu auto`, file2video starts again on the CPU.

### GPU drivers

Before every `encode`, file2video checks whether the GPUs can encode. When a better driver exists, it shows what it wants to install and asks for permission, in the terminal or in the window. Nothing is installed without a yes, and after a no it does not ask again; `file2video drivers` always checks again. Without anyone to ask, for example in a script, it prints the advice and encodes on the CPU.

| System | What happens |
| --- | --- |
| Windows | Looks for a newer driver on Windows Update, at most once a week (immediately when a GPU has no driver), and installs it from there. NVIDIA, AMD and Intel sometimes have an even newer driver on their own site. |
| Ubuntu | NVIDIA: `ubuntu-drivers install`. AMD and Intel: the VA-API packages. |
| Debian, Fedora, Arch, Alpine, Void | AMD and Intel: the VA-API packages (on Fedora from [RPM Fusion](https://rpmfusion.org)). openSUSE: Intel only. |
| Other Linux systems | Explains what is missing. NixOS and other systems with a fixed base manage drivers in their own configuration. |
| macOS | Nothing: the driver is part of macOS. |

On Linux it also notices when your account may not use the GPU, and offers to add you to the right group. For NVIDIA outside Ubuntu, follow your distribution's instructions: they depend on the kernel and on Secure Boot.

## Reliability and security

- **Error correction:** Reed-Solomon (255 bytes per codeword) repairs up to half the parity count in corrupted bytes per codeword, which is 2 bytes for a regular video, 16 with `--cells` and 24 for the robust stealth layer. It repairs damaged pixels, not missing frames.
- **The video is not a backup:** cropping, scaling, trimming, dropped frames or another compression (for example by a video platform) make recovery impossible, except with [`--online`](#videos-for-youtube-and-other-sites). Keep the original file.
- **Encryption (default, optional with `--no-password`):** AES-256-GCM with a random salt and nonce per video. The key comes from Argon2id (256 MB of memory, 3 passes, 4 lanes), which makes guessing passwords with graphics cards expensive. `--cells` and `--pbkdf2-iterations` use PBKDF2-HMAC-SHA256 instead, as older versions did; videos from those stay readable. The original filename is encrypted along with the data. A wrong password or a damaged video fails authentication, and no output is written.
- **Without a password (`--no-password`):** anyone who downloads the video can read the file byte for byte; the stored SHA-256 checks integrity only, so decoding still refuses damaged videos but offers no secrecy. The data is scrambled with a public key, because x264 damages runs of equal bytes (programs, disk images) in cells beyond repair otherwise. Older versions cannot read these videos; videos from older versions still decode.
- **What is not hidden:** a regular video visibly shows coloured noise, and its length reveals the approximate file size.

## Build from source

You need a recent stable Rust toolchain (the version used by CI is pinned in [`ci.yml`](.github/workflows/ci.yml)) and FFmpeg with `libx264` and `libvpx-vp9` for the tests.

```sh
cargo build --release --locked      # binary: target/release/file2video
cargo test --release --locked
cargo clippy --locked --all-targets -- -D warnings
```

A program that you build like this has no FFmpeg inside. To put it in, on Linux or macOS (this needs `git`, `cmake`, `nasm`, `pkg-config` and, from `pip`, `meson`, `ninja` and `ziglang`):

```sh
scripts/build_ffmpeg.sh linux-x86_64 ffmpeg-build
mkdir -p bundle
python3 scripts/pack_ffmpeg.py linux-x86_64 ffmpeg-build bundle/ffmpeg.bundle
FILE2VIDEO_FFMPEG=bundle/ffmpeg.bundle cargo build --release --locked
```

On ARM64, [`.cargo/config.toml`](.cargo/config.toml) turns on the hardware AES and GHASH code paths. Setting `RUSTFLAGS` yourself overrides that file, so repeat its `--cfg` flags if you do. ARM64 builds also need a C compiler (for the SHA-256 dependency).

[`tests/damage.rs`](tests/damage.rs) compresses every kind of video more and more until it breaks, and fails when one survives less than before. On GitHub, the page of every run shows the result as a table.

Optional error-correction throughput measurement:

```sh
cargo test --release --locked ecc_throughput -- --ignored --nocapture
```

CI builds and tests Windows x64, Linux x64/ARM64 and macOS x64/ARM64.

### The code for websites

- [`src/sites.rs`](src/sites.rs) has one table with everything file2video knows of a website: its name, limits, upload page and links. When a website changes a limit, only that table changes (and the one in this file).
- [`src/fetch.rs`](src/fetch.rs) gets yt-dlp and downloads videos, the same way for all of them. [`src/web.rs`](src/web.rs) sends the requests.
- [`src/youtube`](src/youtube): `setup.rs` has the steps to register at Google, `account.rs` logs in, `upload.rs` follows the video while it is made, and `web.rs` has the addresses of Google.
- [`src/odysee`](src/odysee): `api.rs` has the addresses of Odysee, `account.rs` logs in, and `upload.rs` sends a video and publishes it.
- [`src/vk.rs`](src/vk.rs) and [`src/rumble.rs`](src/rumble.rs) do the same for VK Video and Rumble.
- [`src/uploads.rs`](src/uploads.rs) has what those three share, and says what another website needs.

[`tests/youtube.rs`](tests/youtube.rs), [`tests/odysee.rs`](tests/odysee.rs) and [`tests/forms.rs`](tests/forms.rs) run this against imitations of the websites, so the tests need no account and no internet.

## Releases

- Every push to `main` that passes all platform builds publishes a release tagged `build-<commit>` with all six archives and their SHA-256 files. A rerun never creates a duplicate.
- The [performance workflow](.github/workflows/performance.yml) measures encode/decode speed and MP4 size for several x264 presets and block sizes on Linux x64/ARM64, Windows x64 and macOS ARM64, and publishes the combined results as a workflow artifact plus a commit to the repository as `benchmark-workflow-results-<UTC timestamp>.csv` and `.md`. Run it from the Actions tab (with a custom payload size or preset list) or wait for the weekly scheduled run.
- Pushing a tag `vX.Y.Z` that matches the version in `Cargo.toml` publishes a numbered release.
- Every pull request gets one comment with download links for all five platforms, built from its latest commit and updated after each push. Downloading requires a GitHub account; the builds expire after 30 days.
