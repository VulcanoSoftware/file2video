# file2video benchmark results

| Parameter | Value |
| --- | --- |
| GPU acceleration | off |
| Source commit | 94215f51eb8863f28750013063e418d1ae85a293 |
| Workflow run | https://github.com/VulcanoSoftware/file2video/actions/runs/47819770992 |
| Trigger | schedule |
| Generated | 2026-12-07 12:28:13 UTC |

## Overview

| Platform | Scenario | Best encode | Best decode | Status |
| --- | --- | ---: | ---: | --- |
| linux-aarch64 | faster-block12 | 8.57 MB/s (base) | 10.17 MB/s (intra+chroma) | measured |
| linux-aarch64 | faster-block8 | 8.41 MB/s (base) | 10.13 MB/s (intra+chroma) | measured |
| linux-aarch64 | ultrafast-block12 | 25.44 MB/s (base) | 27.78 MB/s (base) | measured |
| linux-aarch64 | ultrafast-block8 | 24.28 MB/s (base) | 33.26 MB/s (base) | measured |
| linux-aarch64 | veryslow-block12 | 0.74 MB/s (base) | 9.80 MB/s (intra+chroma) | measured |
| linux-aarch64 | veryslow-block8 | 1.09 MB/s (base) | 10.75 MB/s (intra) | partial |
| linux-x86_64 | faster-block12 | 9.94 MB/s (base) | 11.85 MB/s (intra+chroma) | measured |
| linux-x86_64 | faster-block8 | 10.24 MB/s (base) | 10.14 MB/s (intra+chroma) | measured |
| linux-x86_64 | ultrafast-block12 | 36.95 MB/s (base) | 47.34 MB/s (base) | measured |
| linux-x86_64 | ultrafast-block8 | 40.10 MB/s (base) | 40.61 MB/s (base) | measured |
| linux-x86_64 | veryslow-block12 | 0.62 MB/s (base) | 8.75 MB/s (intra+chroma) | measured |
| linux-x86_64 | veryslow-block8 | 0.82 MB/s (base) | 10.19 MB/s (intra+chroma) | measured |
| macos-aarch64 | faster-block12 | 5.26 MB/s (base) | 5.70 MB/s (intra) | measured |
| macos-aarch64 | faster-block8 | 5.85 MB/s (base) | 5.08 MB/s (intra+chroma) | measured |
| macos-aarch64 | ultrafast-block12 | 20.05 MB/s (base) | 14.75 MB/s (base) | measured |
| macos-aarch64 | ultrafast-block8 | 21.08 MB/s (base) | 16.65 MB/s (base) | measured |
| macos-aarch64 | veryslow-block12 | 0.56 MB/s (chroma) | 6.15 MB/s (intra+chroma) | measured |
| macos-aarch64 | veryslow-block8 | 0.69 MB/s (base) | 5.28 MB/s (intra+chroma) | measured |
| windows-x86_64 | faster-block12 | 8.42 MB/s (base) | 8.96 MB/s (intra+chroma) | measured |
| windows-x86_64 | faster-block8 | 8.59 MB/s (base) | 8.12 MB/s (intra+chroma) | measured |
| windows-x86_64 | ultrafast-block12 | 29.36 MB/s (chroma) | 35.32 MB/s (base) | measured |
| windows-x86_64 | ultrafast-block8 | 46.92 MB/s (base) | 33.47 MB/s (intra+chroma) | measured |
| windows-x86_64 | veryslow-block12 | 0.79 MB/s (base) | 10.81 MB/s (intra+chroma) | measured |
| windows-x86_64 | veryslow-block8 | 0.59 MB/s (base) | 10.27 MB/s (intra) | partial |

## linux-aarch64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1020-azure |
| CPU | Neoverse-V3 |
| CPU cores | 4 |
| Memory | 15.6 GiB |
| Disk (workspace) | 145G total, 105G free |
| FFmpeg | ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.867 | 8.57 | 1.121 | 14.27 | 2.988 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.308 | 12.23 | 1.542 | 10.38 | 2.850 | 25.3 | 158% | measured |
| cpu | chroma | 391 | 1.626 | 9.84 | 1.010 | 15.84 | 2.636 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.184 | 13.51 | 1.573 | 10.17 | 2.757 | 25.0 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.903 | 8.41 | 1.076 | 14.87 | 2.979 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.303 | 12.28 | 1.522 | 10.51 | 2.825 | 25.4 | 158% | measured |
| cpu | chroma | 391 | 1.601 | 9.99 | 1.024 | 15.62 | 2.625 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.090 | 14.68 | 1.580 | 10.13 | 2.670 | 25.0 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.629 | 25.44 | 0.576 | 27.78 | 1.205 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.554 | 28.88 | 0.493 | 32.45 | 1.047 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.474 | 33.76 | 0.451 | 35.48 | 0.925 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.486 | 32.92 | 0.467 | 34.26 | 0.953 | 37.0 | 232% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.659 | 24.28 | 0.481 | 33.26 | 1.140 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.555 | 28.83 | 0.415 | 38.55 | 0.970 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.517 | 30.95 | 0.380 | 42.11 | 0.897 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.499 | 32.06 | 0.392 | 40.82 | 0.891 | 37.0 | 232% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 21.497 | 0.74 | 1.453 | 11.01 | 22.950 | 26.5 | 165% | measured |
| cpu | intra | 586 | 7.750 | 2.06 | 1.537 | 10.41 | 9.287 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 18.788 | 0.85 | 1.325 | 12.08 | 20.113 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 6.911 | 2.32 | 1.632 | 9.80 | 8.543 | 25.5 | 159% | measured |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 14.630 | 1.09 | 1.366 | 11.71 | 15.996 | 26.4 | 165% | measured |
| cpu | intra | 586 | 6.363 | 2.51 | 1.489 | 10.75 | 7.852 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 13.494 | 1.19 | 1.312 | 12.20 | 14.806 | 26.8 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

## linux-x86_64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1020-azure |
| CPU | AMD EPYC 9V74 80-Core Processor |
| CPU cores | 4 |
| Memory | 15.6 GiB |
| Disk (workspace) | 145G total, 84G free |
| FFmpeg | ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.609 | 9.94 | 0.976 | 16.39 | 2.585 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.156 | 13.84 | 1.329 | 12.04 | 2.485 | 25.5 | 159% | measured |
| cpu | chroma | 391 | 1.321 | 12.11 | 0.897 | 17.84 | 2.218 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.064 | 15.04 | 1.350 | 11.85 | 2.414 | 25.0 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.562 | 10.24 | 1.121 | 14.27 | 2.683 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.136 | 14.08 | 1.556 | 10.28 | 2.692 | 25.5 | 159% | measured |
| cpu | chroma | 391 | 1.364 | 11.73 | 1.082 | 14.79 | 2.446 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 0.988 | 16.19 | 1.578 | 10.14 | 2.566 | 25.1 | 157% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.433 | 36.95 | 0.338 | 47.34 | 0.771 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.394 | 40.61 | 0.291 | 54.98 | 0.685 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.368 | 43.48 | 0.283 | 56.54 | 0.651 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.367 | 43.60 | 0.286 | 55.94 | 0.653 | 37.0 | 232% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.399 | 40.10 | 0.394 | 40.61 | 0.793 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.350 | 45.71 | 0.350 | 45.71 | 0.700 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.292 | 54.79 | 0.335 | 47.76 | 0.627 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.301 | 53.16 | 0.345 | 46.38 | 0.646 | 37.0 | 232% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 25.875 | 0.62 | 1.593 | 10.04 | 27.468 | 26.4 | 165% | measured |
| cpu | intra | 586 | 10.091 | 1.59 | 1.682 | 9.51 | 11.773 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 23.063 | 0.69 | 1.484 | 10.78 | 24.547 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 9.100 | 1.76 | 1.828 | 8.75 | 10.928 | 25.5 | 159% | measured |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 19.591 | 0.82 | 1.371 | 11.67 | 20.962 | 26.5 | 166% | measured |
| cpu | intra | 586 | 7.712 | 2.07 | 1.457 | 10.98 | 9.169 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 17.721 | 0.90 | 1.276 | 12.54 | 18.997 | 26.8 | 167% | measured |
| cpu | intra+chroma | 391 | 6.864 | 2.33 | 1.570 | 10.19 | 8.434 | 25.5 | 159% | measured |

## macos-aarch64

| Property | Value |
| --- | --- |
| Operating system | macOS 15.8.2 (arm64) |
| Kernel | 24.6.0 |
| CPU | Apple M1 (Virtual) |
| CPU cores | 3 |
| Memory | 7 GiB |
| Disk (workspace) | 320Gi total, 43Gi free |
| FFmpeg | ffmpeg version 9.1 Copyright (c) 2000-2026 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 3.042 | 5.26 | 1.986 | 8.06 | 5.028 | 27.2 | 170% | measured |
| cpu | intra | 586 | 2.133 | 7.50 | 2.806 | 5.70 | 4.939 | 25.3 | 158% | measured |
| cpu | chroma | 391 | 2.425 | 6.60 | 1.664 | 9.62 | 4.089 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.855 | 8.63 | 2.781 | 5.75 | 4.636 | 25.1 | 157% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 2.735 | 5.85 | 1.807 | 8.85 | 4.542 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.995 | 8.02 | 2.956 | 5.41 | 4.951 | 25.3 | 158% | measured |
| cpu | chroma | 391 | 2.531 | 6.32 | 1.758 | 9.10 | 4.289 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.787 | 8.95 | 3.151 | 5.08 | 4.938 | 25.0 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.798 | 20.05 | 1.085 | 14.75 | 1.883 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.691 | 23.15 | 0.878 | 18.22 | 1.569 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.550 | 29.09 | 0.719 | 22.25 | 1.269 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.473 | 33.83 | 0.925 | 17.30 | 1.398 | 37.0 | 232% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.759 | 21.08 | 0.961 | 16.65 | 1.720 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.688 | 23.26 | 0.858 | 18.65 | 1.546 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.729 | 21.95 | 0.683 | 23.43 | 1.412 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.744 | 21.51 | 0.670 | 23.88 | 1.414 | 37.0 | 232% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 25.327 | 0.63 | 2.326 | 6.88 | 27.653 | 26.4 | 165% | measured |
| cpu | intra | 586 | 9.939 | 1.61 | 2.564 | 6.24 | 12.503 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 28.542 | 0.56 | 2.226 | 7.19 | 30.768 | 26.8 | 167% | measured |
| cpu | intra+chroma | 391 | 9.145 | 1.75 | 2.602 | 6.15 | 11.747 | 25.5 | 159% | measured |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 23.185 | 0.69 | 1.898 | 8.43 | 25.083 | 26.5 | 166% | measured |
| cpu | intra | 586 | 10.607 | 1.51 | 2.310 | 6.93 | 12.917 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 21.354 | 0.75 | 2.243 | 7.13 | 23.597 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 11.850 | 1.35 | 3.032 | 5.28 | 14.882 | 25.5 | 159% | measured |

## windows-x86_64

| Property | Value |
| --- | --- |
| Operating system | Microsoft Windows Server 2022 Datacenter |
| Kernel | 3.6.10-5a1665c8.x86_64 |
| CPU | AMD EPYC 7763 64-Core Processor |
| CPU cores | 4 |
| Memory | 16 GiB |
| Disk (workspace) | 255 GB total, 79 GB free |
| FFmpeg | ffmpeg version 9.1-essentials_build-www.gyan.dev Copyright (c) 2000-2026 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.901 | 8.42 | 1.148 | 13.94 | 3.049 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.298 | 12.33 | 1.640 | 9.76 | 2.938 | 25.4 | 159% | measured |
| cpu | chroma | 391 | 1.790 | 8.94 | 1.189 | 13.46 | 2.979 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.257 | 12.73 | 1.786 | 8.96 | 3.043 | 25.1 | 157% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 1.862 | 8.59 | 1.324 | 12.08 | 3.186 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.307 | 12.24 | 1.856 | 8.62 | 3.163 | 25.5 | 159% | measured |
| cpu | chroma | 391 | 1.649 | 9.70 | 1.366 | 11.71 | 3.015 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.207 | 13.26 | 1.971 | 8.12 | 3.178 | 25.1 | 157% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.356 | 44.94 | 0.453 | 35.32 | 0.809 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.318 | 50.31 | 0.394 | 40.61 | 0.712 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.545 | 29.36 | 0.380 | 42.11 | 0.925 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.285 | 56.14 | 0.386 | 41.45 | 0.671 | 37.0 | 232% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 0.341 | 46.92 | 0.454 | 35.24 | 0.795 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.310 | 51.61 | 0.387 | 41.34 | 0.697 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.298 | 53.69 | 0.444 | 36.04 | 0.742 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.279 | 57.35 | 0.478 | 33.47 | 0.757 | 37.0 | 232% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 20.168 | 0.79 | 1.208 | 13.25 | 21.376 | 26.5 | 165% | measured |
| cpu | intra | 586 | 7.570 | 2.11 | 1.328 | 12.05 | 8.898 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 17.413 | 0.92 | 1.210 | 13.22 | 18.623 | 26.6 | 167% | measured |
| cpu | intra+chroma | 391 | 6.862 | 2.33 | 1.480 | 10.81 | 8.342 | 25.5 | 159% | measured |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 16.0 MiB (16,777,216 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 586 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 586 | 27.282 | 0.59 | 1.476 | 10.84 | 28.758 | 26.4 | 165% | measured |
| cpu | intra | 586 | 10.090 | 1.59 | 1.558 | 10.27 | 11.648 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 23.494 | 0.68 | 1.447 | 11.06 | 24.941 | 26.8 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |
