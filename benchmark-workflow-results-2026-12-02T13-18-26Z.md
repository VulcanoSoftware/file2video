# file2video benchmark results

| Parameter | Value |
| --- | --- |
| GPU acceleration | off |
| Source commit | e6479a437c4400e599431c556ac5863c1ab4cf7c |
| Workflow run | https://github.com/VulcanoSoftware/file2video/actions/runs/46874504185 |
| Trigger | workflow_dispatch |
| Generated | 2026-12-02 13:18:26 UTC |

## Overview

| Platform | Scenario | Best encode | Best decode | Status |
| --- | --- | ---: | ---: | --- |
| linux-aarch64 | faster-block12 | 9.27 MB/s (base) | 11.22 MB/s (intra+chroma) | measured |
| linux-aarch64 | faster-block8 | 9.21 MB/s (base) | 11.25 MB/s (intra+chroma) | measured |
| linux-aarch64 | ultrafast-block12 | 25.75 MB/s (base) | 37.48 MB/s (base) | measured |
| linux-aarch64 | ultrafast-block8 | 27.14 MB/s (base) | 37.83 MB/s (base) | measured |
| linux-aarch64 | veryslow-block12 | 0.76 MB/s (base) | 11.65 MB/s (intra) | partial |
| linux-aarch64 | veryslow-block8 | 0.78 MB/s (base) | 11.71 MB/s (intra) | partial |
| linux-x86_64 | faster-block12 | 7.76 MB/s (base) | 9.60 MB/s (intra+chroma) | measured |
| linux-x86_64 | faster-block8 | 8.08 MB/s (base) | 10.01 MB/s (intra+chroma) | measured |
| linux-x86_64 | ultrafast-block12 | 41.25 MB/s (base) | 53.27 MB/s (base) | measured |
| linux-x86_64 | ultrafast-block8 | 36.54 MB/s (base) | 53.45 MB/s (base) | measured |
| linux-x86_64 | veryslow-block12 | 0.61 MB/s (base) | 10.08 MB/s (intra) | partial |
| linux-x86_64 | veryslow-block8 | 0.89 MB/s (base) | 11.40 MB/s (intra) | partial |
| macos-aarch64 | faster-block12 | 5.35 MB/s (base) | 6.34 MB/s (intra) | measured |
| macos-aarch64 | faster-block8 | 5.81 MB/s (base) | 6.43 MB/s (intra) | measured |
| macos-aarch64 | ultrafast-block12 | 24.02 MB/s (base) | 24.13 MB/s (chroma) | measured |
| macos-aarch64 | ultrafast-block8 | 21.57 MB/s (chroma) | 18.78 MB/s (base) | measured |
| macos-aarch64 | veryslow-block12 | 0.56 MB/s (base) | 7.12 MB/s (intra) | partial |
| macos-aarch64 | veryslow-block8 | 0.72 MB/s (base) | 8.43 MB/s (base) | partial |
| windows-x86_64 | faster-block12 | 8.44 MB/s (base) | 10.58 MB/s (intra+chroma) | measured |
| windows-x86_64 | faster-block8 | 9.19 MB/s (base) | 9.82 MB/s (intra+chroma) | measured |
| windows-x86_64 | ultrafast-block12 | 73.45 MB/s (intra+chroma) | 66.74 MB/s (base) | measured |
| windows-x86_64 | ultrafast-block8 | 50.24 MB/s (base) | 51.57 MB/s (base) | measured |
| windows-x86_64 | veryslow-block12 | 0.63 MB/s (base) | 11.48 MB/s (intra) | partial |
| windows-x86_64 | veryslow-block8 | 0.64 MB/s (base) | 9.63 MB/s (intra) | partial |

## linux-aarch64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1020-azure |
| CPU | Neoverse-N2 |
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
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 110.453 | 9.27 | 59.351 | 17.25 | 169.804 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 75.931 | 13.49 | 89.657 | 11.42 | 165.588 | 1619.9 | 158% | measured |
| cpu | chroma | 24981 | 95.327 | 10.74 | 55.968 | 18.30 | 151.295 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 67.839 | 15.09 | 91.267 | 11.22 | 159.106 | 1597.2 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 111.136 | 9.21 | 59.458 | 17.22 | 170.594 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 76.291 | 13.42 | 89.903 | 11.39 | 166.194 | 1619.9 | 158% | measured |
| cpu | chroma | 24981 | 95.068 | 10.77 | 56.148 | 18.24 | 151.216 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 66.555 | 15.39 | 91.019 | 11.25 | 157.574 | 1597.7 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 39.765 | 25.75 | 27.322 | 37.48 | 67.087 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 38.070 | 26.90 | 23.586 | 43.42 | 61.656 | 2198.6 | 215% | measured |
| cpu | chroma | 24981 | 32.976 | 31.05 | 20.862 | 49.08 | 53.838 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 33.045 | 30.99 | 20.902 | 48.99 | 53.947 | 2367.1 | 231% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 37.737 | 27.14 | 27.065 | 37.83 | 64.802 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 35.608 | 28.76 | 23.210 | 44.12 | 58.818 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 31.217 | 32.80 | 20.581 | 49.75 | 51.798 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 31.270 | 32.75 | 20.707 | 49.45 | 51.977 | 2367.1 | 231% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1348.397 | 0.76 | 82.823 | 12.36 | 1431.220 | 1688.0 | 165% | measured |
| cpu | intra | 37471 | 486.936 | 2.10 | 87.863 | 11.65 | 574.799 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1201.837 | 0.85 | 74.918 | 13.67 | 1276.755 | 1711.3 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1309.568 | 0.78 | 82.209 | 12.46 | 1391.777 | 1688.6 | 165% | measured |
| cpu | intra | 37471 | 486.740 | 2.10 | 87.483 | 11.71 | 574.223 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1182.516 | 0.87 | 74.564 | 13.73 | 1257.080 | 1711.1 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

## linux-x86_64

| Property | Value |
| --- | --- |
| Operating system | Ubuntu 24.04.5 LTS |
| Kernel | 7.0.0-1018-aws |
| CPU | Intel(R) Xeon(R) 6975P-C |
| CPU cores | 4 |
| Memory | 15.3 GiB |
| Disk (workspace) | 145G total, 88G free |
| FFmpeg | ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 131.913 | 7.76 | 72.271 | 14.17 | 204.184 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 85.291 | 12.01 | 103.760 | 9.87 | 189.051 | 1626.7 | 159% | measured |
| cpu | chroma | 24981 | 114.938 | 8.91 | 69.067 | 14.83 | 184.005 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 76.936 | 13.31 | 106.613 | 9.60 | 183.549 | 1602.2 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 126.665 | 8.08 | 69.645 | 14.70 | 196.310 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 81.623 | 12.55 | 99.565 | 10.28 | 181.188 | 1626.7 | 159% | measured |
| cpu | chroma | 24981 | 108.501 | 9.44 | 66.499 | 15.40 | 175.000 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 73.506 | 13.93 | 102.269 | 10.01 | 175.775 | 1602.1 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 24.826 | 41.25 | 19.222 | 53.27 | 44.048 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 24.335 | 42.08 | 15.781 | 64.89 | 40.116 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 21.069 | 48.60 | 14.876 | 68.84 | 35.945 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 21.019 | 48.72 | 15.223 | 67.27 | 36.242 | 2367.1 | 231% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 28.024 | 36.54 | 19.158 | 53.45 | 47.182 | 2038.1 | 199% | measured |
| cpu | intra | 37471 | 27.322 | 37.48 | 16.056 | 63.78 | 43.378 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 23.670 | 43.26 | 14.884 | 68.80 | 38.554 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 23.795 | 43.03 | 15.240 | 67.19 | 39.035 | 2367.1 | 231% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1672.323 | 0.61 | 93.883 | 10.91 | 1766.206 | 1688.9 | 165% | measured |
| cpu | intra | 37471 | 661.938 | 1.55 | 101.590 | 10.08 | 763.528 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1492.285 | 0.69 | 88.187 | 11.61 | 1580.472 | 1711.5 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1150.277 | 0.89 | 84.020 | 12.19 | 1234.297 | 1688.3 | 165% | measured |
| cpu | intra | 37471 | 452.141 | 2.26 | 89.862 | 11.40 | 542.003 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1029.558 | 0.99 | 78.845 | 12.99 | 1108.403 | 1711.0 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

## macos-aarch64

| Property | Value |
| --- | --- |
| Operating system | macOS 15.8.2 (arm64) |
| Kernel | 24.6.0 |
| CPU | Apple M1 (Virtual) |
| CPU cores | 3 |
| Memory | 7 GiB |
| Disk (workspace) | 320Gi total, 43Gi free |
| FFmpeg | ffmpeg version 9.0.2 Copyright (c) 2000-2026 the FFmpeg developers |
| file2video | file2video 0.1.0 |

### faster-block12

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 191.362 | 5.35 | 118.613 | 8.63 | 309.975 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 123.924 | 8.26 | 161.569 | 6.34 | 285.493 | 1620.1 | 158% | measured |
| cpu | chroma | 24981 | 152.641 | 6.71 | 92.917 | 11.02 | 245.558 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 121.367 | 8.44 | 147.825 | 6.93 | 269.192 | 1597.8 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 176.223 | 5.81 | 109.473 | 9.35 | 285.696 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 137.086 | 7.47 | 159.248 | 6.43 | 296.334 | 1620.0 | 158% | measured |
| cpu | chroma | 24981 | 146.922 | 6.97 | 84.772 | 12.08 | 231.694 | 1768.1 | 173% | measured |
| cpu | intra+chroma | 24981 | 100.937 | 10.14 | 132.961 | 7.70 | 233.898 | 1597.7 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 42.626 | 24.02 | 40.473 | 25.30 | 83.099 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 29.683 | 34.50 | 31.875 | 32.13 | 61.558 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 38.421 | 26.65 | 42.434 | 24.13 | 80.855 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 35.606 | 28.76 | 35.143 | 29.14 | 70.749 | 2367.1 | 231% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 39.826 | 25.71 | 54.529 | 18.78 | 94.355 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 35.413 | 28.92 | 35.893 | 28.53 | 71.306 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 47.476 | 21.57 | 36.667 | 27.93 | 84.143 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 31.777 | 32.22 | 44.016 | 23.26 | 75.793 | 2367.1 | 231% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1841.998 | 0.56 | 128.348 | 7.98 | 1970.346 | 1687.1 | 165% | measured |
| cpu | intra | 37471 | 801.851 | 1.28 | 143.815 | 7.12 | 945.666 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1580.572 | 0.65 | 122.099 | 8.39 | 1702.671 | 1711.2 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1424.873 | 0.72 | 121.543 | 8.43 | 1546.416 | 1688.6 | 165% | measured |
| cpu | intra | 37471 | 660.205 | 1.55 | 117.560 | 8.71 | 777.765 | 1636.6 | 160% | measured |
| cpu | chroma | 24981 | 1291.580 | 0.79 | 109.238 | 9.37 | 1400.818 | 1710.8 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

## windows-x86_64

| Property | Value |
| --- | --- |
| Operating system | Microsoft Windows Server 2022 Datacenter |
| Kernel | 3.6.10-5a1665c8.x86_64 |
| CPU | INTEL(R) XEON(R) PLATINUM 8573C |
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
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 121.304 | 8.44 | 62.930 | 16.27 | 184.234 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 79.283 | 12.92 | 91.351 | 11.21 | 170.634 | 1626.8 | 159% | measured |
| cpu | chroma | 24981 | 104.739 | 9.78 | 61.440 | 16.67 | 166.179 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 73.733 | 13.89 | 96.773 | 10.58 | 170.506 | 1601.9 | 156% | measured |

### faster-block8

| Parameter | Value |
| --- | --- |
| x264 preset | faster |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 111.429 | 9.19 | 68.174 | 15.02 | 179.603 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 73.327 | 13.96 | 99.419 | 10.30 | 172.746 | 1626.8 | 159% | measured |
| cpu | chroma | 24981 | 94.465 | 10.84 | 66.536 | 15.39 | 161.001 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 67.837 | 15.10 | 104.266 | 9.82 | 172.103 | 1601.8 | 156% | measured |

### ultrafast-block12

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 13.335 | 76.79 | 15.344 | 66.74 | 28.679 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 11.625 | 88.09 | 12.036 | 85.08 | 23.661 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 12.505 | 81.89 | 11.205 | 91.39 | 23.710 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 13.941 | 73.45 | 11.570 | 88.50 | 25.511 | 2367.1 | 231% | measured |

### ultrafast-block8

| Parameter | Value |
| --- | --- |
| x264 preset | ultrafast |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 20.382 | 50.24 | 19.856 | 51.57 | 40.238 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 18.178 | 56.33 | 15.471 | 66.19 | 33.649 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 15.867 | 64.54 | 14.656 | 69.87 | 30.523 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 15.652 | 65.42 | 15.148 | 67.60 | 30.800 | 2367.1 | 231% | measured |

### veryslow-block12

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 12 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1637.741 | 0.63 | 82.282 | 12.45 | 1720.023 | 1688.5 | 165% | measured |
| cpu | intra | 37471 | 644.456 | 1.59 | 89.181 | 11.48 | 733.637 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1465.436 | 0.70 | 80.628 | 12.70 | 1546.064 | 1710.7 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |

### veryslow-block8

| Parameter | Value |
| --- | --- |
| x264 preset | veryslow |
| Block size | 8 px |
| Payload size | 1024.0 MiB (1,073,741,824 bytes) |
| Video resolution | 1920x1080 |
| Video frames | 37471 |

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | Total s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1594.985 | 0.64 | 97.671 | 10.48 | 1692.656 | 1687.8 | 165% | measured |
| cpu | intra | 37471 | 633.690 | 1.62 | 106.335 | 9.63 | 740.025 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1439.976 | 0.71 | 95.455 | 10.73 | 1535.431 | 1710.0 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | - | failed |
