# file2video benchmark results

| Parameter | Value |
| --- | --- |
| GPU acceleration | off |
| Source commit | d790ea58258e0bd925204aca4bef194b485086aa |
| Workflow run | https://github.com/VulcanoSoftware/file2video/actions/runs/50774673450 |
| Trigger | schedule |
| Generated | 2026-12-21 09:59:14 UTC |

## Overview

| Platform | Scenario | Best encode | Best decode | Status |
| --- | --- | ---: | ---: | --- |
| linux-aarch64 | faster-block12 | 9.37 MB/s (base) | 10.48 MB/s (intra+chroma) | measured |
| linux-aarch64 | faster-block8 | 9.57 MB/s (base) | 10.20 MB/s (intra+chroma) | measured |
| linux-aarch64 | ultrafast-block12 | 25.28 MB/s (base) | 31.94 MB/s (base) | measured |
| linux-aarch64 | ultrafast-block8 | 25.60 MB/s (base) | 33.26 MB/s (base) | measured |
| linux-aarch64 | veryslow-block12 | 0.75 MB/s (base) | 9.80 MB/s (intra+chroma) | measured |
| linux-aarch64 | veryslow-block8 | 1.09 MB/s (base) | 10.06 MB/s (intra+chroma) | measured |
| linux-x86_64 | faster-block12 | 7.52 MB/s (base) | 7.93 MB/s (intra+chroma) | measured |
| linux-x86_64 | faster-block8 | 10.28 MB/s (base) | 11.95 MB/s (intra+chroma) | measured |
| linux-x86_64 | ultrafast-block12 | 25.40 MB/s (base) | 28.42 MB/s (base) | measured |
| linux-x86_64 | ultrafast-block8 | 43.01 MB/s (base) | 38.55 MB/s (base) | measured |
| linux-x86_64 | veryslow-block12 | 1.06 MB/s (base) | 11.73 MB/s (intra+chroma) | measured |
| linux-x86_64 | veryslow-block8 | 0.80 MB/s (base) | 9.29 MB/s (intra+chroma) | measured |
| macos-aarch64 | faster-block12 | 6.53 MB/s (base) | 6.03 MB/s (intra+chroma) | measured |
| macos-aarch64 | faster-block8 | 6.38 MB/s (base) | 6.11 MB/s (intra+chroma) | measured |
| macos-aarch64 | ultrafast-block12 | 21.80 MB/s (chroma) | 12.86 MB/s (base) | measured |
| macos-aarch64 | ultrafast-block8 | 17.15 MB/s (intra) | 13.61 MB/s (base) | measured |
| macos-aarch64 | veryslow-block12 | 0.61 MB/s (base) | 5.25 MB/s (intra+chroma) | measured |
| macos-aarch64 | veryslow-block8 | 0.57 MB/s (base) | 5.48 MB/s (intra+chroma) | measured |
| windows-x86_64 | faster-block12 | 9.52 MB/s (chroma) | 8.72 MB/s (intra) | measured |
| windows-x86_64 | faster-block8 | 8.58 MB/s (base) | 8.99 MB/s (intra+chroma) | measured |
| windows-x86_64 | ultrafast-block12 | 19.30 MB/s (intra) | 31.62 MB/s (base) | measured |
| windows-x86_64 | ultrafast-block8 | 31.81 MB/s (chroma) | 34.26 MB/s (base) | measured |
| windows-x86_64 | veryslow-block12 | 0.60 MB/s (base) | 8.64 MB/s (intra) | measured |
| windows-x86_64 | veryslow-block8 | 0.77 MB/s (base) | 9.35 MB/s (intra+chroma) | measured |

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
| cpu | base | 586 | 1.708 | 9.37 | 1.100 | 14.55 | 2.808 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.340 | 11.94 | 1.526 | 10.48 | 2.866 | 25.4 | 158% | measured |
| cpu | chroma | 391 | 1.468 | 10.90 | 1.011 | 15.83 | 2.479 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.068 | 14.98 | 1.527 | 10.48 | 2.595 | 25.0 | 157% | measured |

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
| cpu | base | 586 | 1.672 | 9.57 | 1.048 | 15.27 | 2.720 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.268 | 12.62 | 1.517 | 10.55 | 2.785 | 25.4 | 158% | measured |
| cpu | chroma | 391 | 1.461 | 10.95 | 1.013 | 15.79 | 2.474 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.071 | 14.94 | 1.568 | 10.20 | 2.639 | 25.0 | 156% | measured |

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
| cpu | base | 586 | 0.633 | 25.28 | 0.501 | 31.94 | 1.134 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.591 | 27.07 | 0.430 | 37.21 | 1.021 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.496 | 32.26 | 0.400 | 40.00 | 0.896 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.481 | 33.26 | 0.402 | 39.80 | 0.883 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 0.625 | 25.60 | 0.481 | 33.26 | 1.106 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.596 | 26.85 | 0.428 | 37.38 | 1.024 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.504 | 31.75 | 0.385 | 41.56 | 0.889 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.502 | 31.87 | 0.392 | 40.82 | 0.894 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 21.255 | 0.75 | 1.463 | 10.94 | 22.718 | 26.4 | 165% | measured |
| cpu | intra | 586 | 7.802 | 2.05 | 1.543 | 10.37 | 9.345 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 18.977 | 0.84 | 1.330 | 12.03 | 20.307 | 26.8 | 168% | measured |
| cpu | intra+chroma | 391 | 6.956 | 2.30 | 1.633 | 9.80 | 8.589 | 25.5 | 159% | measured |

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
| cpu | base | 586 | 14.707 | 1.09 | 1.406 | 11.38 | 16.113 | 26.3 | 165% | measured |
| cpu | intra | 586 | 6.367 | 2.51 | 1.484 | 10.78 | 7.851 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 13.495 | 1.19 | 1.269 | 12.61 | 14.764 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 5.713 | 2.80 | 1.590 | 10.06 | 7.303 | 25.5 | 159% | measured |

## linux-x86_64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1020-azure |
| CPU | Intel(R) Xeon(R) 6973P-C |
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
| cpu | base | 586 | 2.129 | 7.52 | 1.383 | 11.57 | 3.512 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.445 | 11.07 | 1.917 | 8.35 | 3.362 | 25.4 | 159% | measured |
| cpu | chroma | 391 | 1.832 | 8.73 | 1.304 | 12.27 | 3.136 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.314 | 12.18 | 2.018 | 7.93 | 3.332 | 25.1 | 157% | measured |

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
| cpu | base | 586 | 1.557 | 10.28 | 0.996 | 16.06 | 2.553 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.417 | 11.29 | 1.337 | 11.97 | 2.754 | 25.5 | 159% | measured |
| cpu | chroma | 391 | 1.385 | 11.55 | 0.925 | 17.30 | 2.310 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.033 | 15.49 | 1.339 | 11.95 | 2.372 | 25.1 | 157% | measured |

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
| cpu | base | 586 | 0.630 | 25.40 | 0.563 | 28.42 | 1.193 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.503 | 31.81 | 0.466 | 34.33 | 0.969 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.466 | 34.33 | 0.444 | 36.04 | 0.910 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.456 | 35.09 | 0.457 | 35.01 | 0.913 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 0.372 | 43.01 | 0.415 | 38.55 | 0.787 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.343 | 46.65 | 0.345 | 46.38 | 0.688 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.299 | 53.51 | 0.335 | 47.76 | 0.634 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.299 | 53.51 | 0.342 | 46.78 | 0.641 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 15.127 | 1.06 | 1.240 | 12.90 | 16.367 | 26.3 | 164% | measured |
| cpu | intra | 586 | 6.220 | 2.57 | 1.291 | 12.39 | 7.511 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 13.578 | 1.18 | 1.129 | 14.17 | 14.707 | 26.6 | 166% | measured |
| cpu | intra+chroma | 391 | 5.545 | 2.89 | 1.364 | 11.73 | 6.909 | 25.5 | 159% | measured |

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
| cpu | base | 586 | 19.994 | 0.80 | 1.478 | 10.83 | 21.472 | 26.4 | 165% | measured |
| cpu | intra | 586 | 8.042 | 1.99 | 1.604 | 9.98 | 9.646 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 18.357 | 0.87 | 1.449 | 11.04 | 19.806 | 26.8 | 167% | measured |
| cpu | intra+chroma | 391 | 7.347 | 2.18 | 1.722 | 9.29 | 9.069 | 25.5 | 159% | measured |

## macos-aarch64

| Property | Value |
| --- | --- |
| Operating system | macOS 15.8.3 (arm64) |
| Kernel | 24.6.0 |
| CPU | Apple M1 (Virtual) |
| CPU cores | 3 |
| Memory | 7 GiB |
| Disk (workspace) | 320Gi total, 44Gi free |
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
| cpu | base | 586 | 2.450 | 6.53 | 1.643 | 9.74 | 4.093 | 27.2 | 170% | measured |
| cpu | intra | 586 | 1.830 | 8.74 | 2.406 | 6.65 | 4.236 | 25.4 | 158% | measured |
| cpu | chroma | 391 | 2.201 | 7.27 | 1.432 | 11.17 | 3.633 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.664 | 9.62 | 2.655 | 6.03 | 4.319 | 25.0 | 156% | measured |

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
| cpu | base | 586 | 2.506 | 6.38 | 1.848 | 8.66 | 4.354 | 27.2 | 170% | measured |
| cpu | intra | 586 | 2.084 | 7.68 | 2.594 | 6.17 | 4.678 | 25.3 | 158% | measured |
| cpu | chroma | 391 | 2.217 | 7.22 | 1.505 | 10.63 | 3.722 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.718 | 9.31 | 2.620 | 6.11 | 4.338 | 25.0 | 156% | measured |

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
| cpu | base | 586 | 0.631 | 25.36 | 1.244 | 12.86 | 1.875 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.702 | 22.79 | 0.974 | 16.43 | 1.676 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.734 | 21.80 | 0.897 | 17.84 | 1.631 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.647 | 24.73 | 0.763 | 20.97 | 1.410 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 0.932 | 17.17 | 1.176 | 13.61 | 2.108 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.933 | 17.15 | 0.793 | 20.18 | 1.726 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.696 | 22.99 | 0.731 | 21.89 | 1.427 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.528 | 30.30 | 1.017 | 15.73 | 1.545 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 26.400 | 0.61 | 2.202 | 7.27 | 28.602 | 26.3 | 165% | measured |
| cpu | intra | 586 | 11.151 | 1.43 | 2.319 | 6.90 | 13.470 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 20.885 | 0.77 | 1.998 | 8.01 | 22.883 | 26.8 | 168% | measured |
| cpu | intra+chroma | 391 | 11.024 | 1.45 | 3.049 | 5.25 | 14.073 | 25.5 | 159% | measured |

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
| cpu | base | 586 | 27.879 | 0.57 | 2.207 | 7.25 | 30.086 | 26.4 | 165% | measured |
| cpu | intra | 586 | 9.905 | 1.62 | 2.354 | 6.80 | 12.259 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 22.273 | 0.72 | 1.792 | 8.93 | 24.065 | 26.8 | 167% | measured |
| cpu | intra+chroma | 391 | 9.136 | 1.75 | 2.920 | 5.48 | 12.056 | 25.5 | 159% | measured |

## windows-x86_64

| Property | Value |
| --- | --- |
| Operating system | Microsoft Windows Server 2022 Datacenter |
| Kernel | 3.6.12-d25c02bd.x86_64 |
| CPU | INTEL(R) XEON(R) PLATINUM 8573C |
| CPU cores | 4 |
| Memory | 16 GiB |
| Disk (workspace) | 255 GB total, 76 GB free |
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
| cpu | base | 586 | 1.566 | 10.22 | 0.953 | 16.79 | 2.519 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.123 | 14.25 | 1.835 | 8.72 | 2.958 | 25.4 | 159% | measured |
| cpu | chroma | 391 | 1.681 | 9.52 | 0.991 | 16.15 | 2.672 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.357 | 11.79 | 1.778 | 9.00 | 3.135 | 25.1 | 157% | measured |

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
| cpu | base | 586 | 1.865 | 8.58 | 1.135 | 14.10 | 3.000 | 27.3 | 171% | measured |
| cpu | intra | 586 | 1.299 | 12.32 | 1.585 | 10.09 | 2.884 | 25.4 | 159% | measured |
| cpu | chroma | 391 | 1.641 | 9.75 | 1.130 | 14.16 | 2.771 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.209 | 13.23 | 1.780 | 8.99 | 2.989 | 25.1 | 157% | measured |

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
| cpu | base | 586 | 0.353 | 45.33 | 0.506 | 31.62 | 0.859 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.829 | 19.30 | 0.429 | 37.30 | 1.258 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.325 | 49.23 | 0.426 | 37.56 | 0.751 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.631 | 25.36 | 0.418 | 38.28 | 1.049 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 0.335 | 47.76 | 0.467 | 34.26 | 0.802 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.308 | 51.95 | 0.399 | 40.10 | 0.707 | 34.4 | 215% | measured |
| cpu | chroma | 391 | 0.503 | 31.81 | 0.387 | 41.34 | 0.890 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.469 | 34.12 | 0.389 | 41.13 | 0.858 | 37.0 | 232% | measured |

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
| cpu | base | 586 | 26.858 | 0.60 | 1.536 | 10.42 | 28.394 | 26.4 | 165% | measured |
| cpu | intra | 586 | 11.487 | 1.39 | 1.852 | 8.64 | 13.339 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 23.037 | 0.69 | 1.437 | 11.13 | 24.474 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 9.242 | 1.73 | 1.738 | 9.21 | 10.980 | 25.5 | 159% | measured |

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
| cpu | base | 586 | 20.878 | 0.77 | 1.410 | 11.35 | 22.288 | 26.4 | 165% | measured |
| cpu | intra | 586 | 8.311 | 1.93 | 1.524 | 10.50 | 9.835 | 25.6 | 160% | measured |
| cpu | chroma | 391 | 18.328 | 0.87 | 1.405 | 11.39 | 19.733 | 26.7 | 167% | measured |
| cpu | intra+chroma | 391 | 7.484 | 2.14 | 1.711 | 9.35 | 9.195 | 25.5 | 159% | measured |
