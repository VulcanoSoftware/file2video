# file2video benchmark results

| Parameter | Value |
| --- | --- |
| GPU acceleration | off |
| Source commit | 0b278e21f9a2945afc20ab497960dd5090640c28 |
| Workflow run | https://github.com/VulcanoSoftware/file2video/actions/runs/52277520411 |
| Trigger | schedule |
| Generated | 2026-12-28 13:14:39 UTC |

## Overview

| Platform | Scenario | Best encode | Best decode | Status |
| --- | --- | ---: | ---: | --- |
| linux-aarch64 | faster-block12 | 12.01 MB/s (base) | 15.44 MB/s (base) | measured |
| linux-aarch64 | faster-block8 | 13.06 MB/s (base) | 15.72 MB/s (base) | measured |
| linux-aarch64 | ultrafast-block12 | 33.06 MB/s (base) | 43.01 MB/s (base) | measured |
| linux-aarch64 | ultrafast-block8 | 32.85 MB/s (base) | 45.20 MB/s (base) | measured |
| linux-aarch64 | veryslow-block12 | 2.01 MB/s (intra) | 15.08 MB/s (intra) | measured |
| linux-aarch64 | veryslow-block8 | 2.01 MB/s (intra) | 14.72 MB/s (chroma) | measured |
| linux-x86_64 | faster-block12 | 12.96 MB/s (base) | 14.65 MB/s (chroma) | measured |
| linux-x86_64 | faster-block8 | 11.76 MB/s (base) | 15.38 MB/s (base) | measured |
| linux-x86_64 | ultrafast-block12 | 26.40 MB/s (base) | 45.85 MB/s (chroma) | measured |
| linux-x86_64 | ultrafast-block8 | 38.46 MB/s (base) | 54.79 MB/s (base) | measured |
| linux-x86_64 | veryslow-block12 | 2.50 MB/s (intra) | 16.44 MB/s (intra) | measured |
| linux-x86_64 | veryslow-block8 | 2.15 MB/s (intra) | 14.11 MB/s (chroma) | measured |
| macos-aarch64 | faster-block12 | 7.34 MB/s (base) | 9.32 MB/s (chroma) | measured |
| macos-aarch64 | faster-block8 | 7.82 MB/s (chroma) | 8.38 MB/s (base) | measured |
| macos-aarch64 | ultrafast-block12 | 37.21 MB/s (base) | 32.65 MB/s (base) | measured |
| macos-aarch64 | ultrafast-block8 | 19.05 MB/s (base) | 24.02 MB/s (base) | measured |
| macos-aarch64 | veryslow-block12 | 1.11 MB/s (intra) | 7.72 MB/s (chroma) | measured |
| macos-aarch64 | veryslow-block8 | 1.19 MB/s (intra) | 9.07 MB/s (chroma) | measured |
| windows-x86_64 | faster-block12 | 10.85 MB/s (intra) | 13.40 MB/s (chroma) | measured |
| windows-x86_64 | faster-block8 | 12.07 MB/s (base) | 11.99 MB/s (chroma) | measured |
| windows-x86_64 | ultrafast-block12 | 43.72 MB/s (chroma) | 44.57 MB/s (intra+chroma) | measured |
| windows-x86_64 | ultrafast-block8 | 39.12 MB/s (intra+chroma) | 64.78 MB/s (intra+chroma) | measured |
| windows-x86_64 | veryslow-block12 | 1.51 MB/s (intra) | 12.89 MB/s (chroma) | measured |
| windows-x86_64 | veryslow-block8 | 1.44 MB/s (intra) | 12.33 MB/s (chroma) | measured |

## linux-aarch64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1020-azure |
| CPU | Neoverse-N2 |
| CPU cores | 4 |
| Memory | 15.6 GiB |
| Disk (workspace) | 145G total, 104G free |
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
| cpu | base | 586 | 1.332 | 12.01 | 1.036 | 15.44 | 2.368 | 26.3 | 165% | measured |
| cpu | intra | 586 | 1.254 | 12.76 | 0.986 | 16.23 | 2.240 | 26.3 | 164% | measured |
| cpu | chroma | 391 | 1.138 | 14.06 | 1.011 | 15.83 | 2.149 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.062 | 15.07 | 0.956 | 16.74 | 2.018 | 26.0 | 163% | measured |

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
| cpu | base | 586 | 1.225 | 13.06 | 1.018 | 15.72 | 2.243 | 26.3 | 165% | measured |
| cpu | intra | 586 | 1.159 | 13.81 | 0.982 | 16.29 | 2.141 | 26.3 | 164% | measured |
| cpu | chroma | 391 | 1.017 | 15.73 | 0.992 | 16.13 | 2.009 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 0.952 | 16.81 | 0.927 | 17.26 | 1.879 | 26.0 | 163% | measured |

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
| cpu | base | 586 | 0.484 | 33.06 | 0.372 | 43.01 | 0.856 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.434 | 36.87 | 0.356 | 44.94 | 0.790 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.331 | 48.34 | 0.342 | 46.78 | 0.673 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.338 | 47.34 | 0.348 | 45.98 | 0.686 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 0.487 | 32.85 | 0.354 | 45.20 | 0.841 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.414 | 38.65 | 0.343 | 46.65 | 0.757 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.339 | 47.20 | 0.332 | 48.19 | 0.671 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.334 | 47.90 | 0.326 | 49.08 | 0.660 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 5.296 | 3.02 | 1.048 | 15.27 | 6.344 | 26.7 | 167% | measured |
| cpu | intra | 586 | 7.961 | 2.01 | 1.061 | 15.08 | 9.022 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 4.459 | 3.59 | 1.060 | 15.09 | 5.519 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 7.047 | 2.27 | 1.009 | 15.86 | 8.056 | 27.1 | 169% | measured |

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
| cpu | base | 586 | 5.385 | 2.97 | 1.038 | 15.41 | 6.423 | 26.7 | 167% | measured |
| cpu | intra | 586 | 7.963 | 2.01 | 1.053 | 15.19 | 9.016 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 4.576 | 3.50 | 1.087 | 14.72 | 5.663 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 7.175 | 2.23 | 1.014 | 15.78 | 8.189 | 27.1 | 169% | measured |

## linux-x86_64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1018-aws |
| CPU | Intel(R) Xeon(R) 6975P-C |
| CPU cores | 4 |
| Memory | 15.3 GiB |
| Disk (workspace) | 145G total, 87G free |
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
| cpu | base | 586 | 1.235 | 12.96 | 1.072 | 14.93 | 2.307 | 26.4 | 165% | measured |
| cpu | intra | 586 | 1.124 | 14.23 | 1.047 | 15.28 | 2.171 | 26.4 | 165% | measured |
| cpu | chroma | 391 | 1.014 | 15.78 | 1.092 | 14.65 | 2.106 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 0.954 | 16.77 | 1.022 | 15.66 | 1.976 | 26.0 | 163% | measured |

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
| cpu | base | 586 | 1.361 | 11.76 | 1.040 | 15.38 | 2.401 | 26.4 | 165% | measured |
| cpu | intra | 586 | 1.230 | 13.01 | 1.025 | 15.61 | 2.255 | 26.4 | 165% | measured |
| cpu | chroma | 391 | 1.184 | 13.51 | 1.029 | 15.55 | 2.213 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.098 | 14.57 | 0.982 | 16.29 | 2.080 | 26.1 | 163% | measured |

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
| cpu | base | 586 | 0.606 | 26.40 | 0.337 | 47.48 | 0.943 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.466 | 34.33 | 0.341 | 46.92 | 0.807 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.399 | 40.10 | 0.349 | 45.85 | 0.748 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.362 | 44.20 | 0.345 | 46.38 | 0.707 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 0.416 | 38.46 | 0.292 | 54.79 | 0.708 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.403 | 39.70 | 0.286 | 55.94 | 0.689 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.362 | 44.20 | 0.280 | 57.14 | 0.642 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.353 | 45.33 | 0.286 | 55.94 | 0.639 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 4.341 | 3.69 | 0.935 | 17.11 | 5.276 | 26.7 | 167% | measured |
| cpu | intra | 586 | 6.395 | 2.50 | 0.973 | 16.44 | 7.368 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 3.668 | 4.36 | 0.951 | 16.82 | 4.619 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 5.851 | 2.73 | 0.919 | 17.41 | 6.770 | 27.1 | 169% | measured |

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
| cpu | base | 586 | 4.938 | 3.24 | 1.111 | 14.40 | 6.049 | 26.7 | 167% | measured |
| cpu | intra | 586 | 7.456 | 2.15 | 1.094 | 14.63 | 8.550 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 4.165 | 3.84 | 1.134 | 14.11 | 5.299 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 6.689 | 2.39 | 1.062 | 15.07 | 7.751 | 27.1 | 169% | measured |

## macos-aarch64

| Property | Value |
| --- | --- |
| Operating system | macOS 15.8.3 (arm64) |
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
| cpu | base | 586 | 2.179 | 7.34 | 1.620 | 9.88 | 3.799 | 26.3 | 165% | measured |
| cpu | intra | 586 | 1.805 | 8.86 | 1.455 | 11.00 | 3.260 | 26.3 | 164% | measured |
| cpu | chroma | 391 | 1.761 | 9.09 | 1.717 | 9.32 | 3.478 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.883 | 8.50 | 1.546 | 10.35 | 3.429 | 26.0 | 162% | measured |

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
| cpu | base | 586 | 2.045 | 7.82 | 1.910 | 8.38 | 3.955 | 26.3 | 165% | measured |
| cpu | intra | 586 | 2.040 | 7.84 | 1.524 | 10.50 | 3.564 | 26.3 | 164% | measured |
| cpu | chroma | 391 | 2.047 | 7.82 | 1.906 | 8.39 | 3.953 | 27.6 | 173% | measured |
| cpu | intra+chroma | 391 | 1.684 | 9.50 | 1.461 | 10.95 | 3.145 | 26.0 | 163% | measured |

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
| cpu | base | 586 | 0.430 | 37.21 | 0.490 | 32.65 | 0.920 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.393 | 40.71 | 0.341 | 46.92 | 0.734 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.336 | 47.62 | 0.389 | 41.13 | 0.725 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.345 | 46.38 | 0.335 | 47.76 | 0.680 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 0.840 | 19.05 | 0.666 | 24.02 | 1.506 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.419 | 38.19 | 0.478 | 33.47 | 0.897 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.536 | 29.85 | 0.529 | 30.25 | 1.065 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.401 | 39.90 | 0.405 | 39.51 | 0.806 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 7.847 | 2.04 | 1.616 | 9.90 | 9.463 | 26.7 | 167% | measured |
| cpu | intra | 586 | 14.478 | 1.11 | 1.469 | 10.89 | 15.947 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 7.911 | 2.02 | 2.072 | 7.72 | 9.983 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 9.802 | 1.63 | 1.345 | 11.90 | 11.147 | 27.1 | 169% | measured |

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
| cpu | base | 586 | 8.793 | 1.82 | 1.592 | 10.05 | 10.385 | 26.7 | 167% | measured |
| cpu | intra | 586 | 13.410 | 1.19 | 1.508 | 10.61 | 14.918 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 7.435 | 2.15 | 1.765 | 9.07 | 9.200 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 11.717 | 1.37 | 1.492 | 10.72 | 13.209 | 27.1 | 169% | measured |

## windows-x86_64

| Property | Value |
| --- | --- |
| Operating system | Microsoft Windows Server 2022 Datacenter |
| Kernel | 3.6.12-d25c02bd.x86_64 |
| CPU | AMD EPYC 7763 64-Core Processor |
| CPU cores | 4 |
| Memory | 16 GiB |
| Disk (workspace) | 255 GB total, 78 GB free |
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
| cpu | base | 586 | 1.313 | 12.19 | 1.071 | 14.94 | 2.384 | 26.4 | 165% | measured |
| cpu | intra | 586 | 1.474 | 10.85 | 1.102 | 14.52 | 2.576 | 26.4 | 165% | measured |
| cpu | chroma | 391 | 1.373 | 11.65 | 1.194 | 13.40 | 2.567 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.233 | 12.98 | 1.153 | 13.88 | 2.386 | 26.0 | 163% | measured |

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
| cpu | base | 586 | 1.326 | 12.07 | 1.065 | 15.02 | 2.391 | 26.4 | 165% | measured |
| cpu | intra | 586 | 1.262 | 12.68 | 1.053 | 15.19 | 2.315 | 26.3 | 165% | measured |
| cpu | chroma | 391 | 1.284 | 12.46 | 1.334 | 11.99 | 2.618 | 27.7 | 173% | measured |
| cpu | intra+chroma | 391 | 1.221 | 13.10 | 1.157 | 13.83 | 2.378 | 26.1 | 163% | measured |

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
| cpu | base | 586 | 0.303 | 52.81 | 0.342 | 46.78 | 0.645 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.279 | 57.35 | 0.342 | 46.78 | 0.621 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.366 | 43.72 | 0.344 | 46.51 | 0.710 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.251 | 63.75 | 0.359 | 44.57 | 0.610 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 0.196 | 81.63 | 0.229 | 69.87 | 0.425 | 31.9 | 199% | measured |
| cpu | intra | 586 | 0.185 | 86.49 | 0.233 | 68.67 | 0.418 | 36.1 | 226% | measured |
| cpu | chroma | 391 | 0.182 | 87.91 | 0.243 | 65.84 | 0.425 | 34.4 | 215% | measured |
| cpu | intra+chroma | 391 | 0.409 | 39.12 | 0.247 | 64.78 | 0.656 | 38.7 | 242% | measured |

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
| cpu | base | 586 | 6.919 | 2.31 | 1.091 | 14.67 | 8.010 | 26.7 | 167% | measured |
| cpu | intra | 586 | 10.604 | 1.51 | 1.139 | 14.05 | 11.743 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 5.872 | 2.72 | 1.241 | 12.89 | 7.113 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 10.231 | 1.56 | 1.216 | 13.16 | 11.447 | 27.1 | 169% | measured |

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
| cpu | base | 586 | 6.927 | 2.31 | 1.094 | 14.63 | 8.021 | 26.7 | 167% | measured |
| cpu | intra | 586 | 11.094 | 1.44 | 1.172 | 13.65 | 12.266 | 27.3 | 171% | measured |
| cpu | chroma | 391 | 6.273 | 2.55 | 1.298 | 12.33 | 7.571 | 28.6 | 179% | measured |
| cpu | intra+chroma | 391 | 9.636 | 1.66 | 1.196 | 13.38 | 10.832 | 27.1 | 169% | measured |
