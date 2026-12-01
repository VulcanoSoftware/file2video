
### linux-aarch64 — faster-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 110.748 | 9.25 | 59.485 | 17.21 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 75.150 | 13.63 | 89.798 | 11.40 | 1620.0 | 158% | measured |
| cpu | chroma | 24981 | 95.146 | 10.76 | 55.942 | 18.30 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 66.431 | 15.41 | 90.992 | 11.25 | 1597.8 | 156% | measured |

### linux-aarch64 — faster-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 109.736 | 9.33 | 59.128 | 17.32 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 73.647 | 13.90 | 89.306 | 11.47 | 1620.1 | 158% | measured |
| cpu | chroma | 24981 | 94.438 | 10.84 | 55.606 | 18.42 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 67.735 | 15.12 | 90.990 | 11.25 | 1597.6 | 156% | measured |

### linux-aarch64 — ultrafast-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 38.221 | 26.79 | 26.912 | 38.05 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 35.335 | 28.98 | 23.109 | 44.31 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 30.358 | 33.73 | 20.438 | 50.10 | 2199.9 | 215% | measured |
| cpu | intra+chroma | 24981 | 31.577 | 32.43 | 20.728 | 49.40 | 2367.1 | 231% | measured |

### linux-aarch64 — ultrafast-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 38.129 | 26.86 | 27.067 | 37.83 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 35.745 | 28.65 | 23.263 | 44.02 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 31.199 | 32.82 | 20.519 | 49.90 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 31.325 | 32.69 | 20.658 | 49.57 | 2367.1 | 231% | measured |

### linux-aarch64 — veryslow-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1325.047 | 0.77 | 82.404 | 12.43 | 1688.5 | 165% | measured |
| cpu | intra | 37471 | 486.883 | 2.10 | 87.631 | 11.69 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1199.561 | 0.85 | 75.008 | 13.65 | 1710.9 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### linux-aarch64 — veryslow-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1352.455 | 0.76 | 83.351 | 12.29 | 1687.9 | 165% | measured |
| cpu | intra | 37471 | 487.764 | 2.10 | 88.013 | 11.63 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1205.333 | 0.85 | 75.205 | 13.62 | 1710.4 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### linux-x86_64 — faster-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 127.386 | 8.04 | 69.869 | 14.66 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 81.313 | 12.59 | 99.571 | 10.28 | 1626.8 | 159% | measured |
| cpu | chroma | 24981 | 109.231 | 9.37 | 66.607 | 15.37 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 73.295 | 13.97 | 102.348 | 10.01 | 1601.8 | 156% | measured |

### linux-x86_64 — faster-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 100.889 | 10.15 | 58.937 | 17.37 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 73.655 | 13.90 | 86.130 | 11.89 | 1626.8 | 159% | measured |
| cpu | chroma | 24981 | 88.343 | 11.59 | 55.956 | 18.30 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 61.261 | 16.72 | 87.975 | 11.64 | 1602.1 | 156% | measured |

### linux-x86_64 — ultrafast-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 25.706 | 39.84 | 19.362 | 52.89 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 24.626 | 41.58 | 15.876 | 64.50 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 21.379 | 47.90 | 14.890 | 68.77 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 21.267 | 48.15 | 15.166 | 67.52 | 2367.1 | 231% | measured |

### linux-x86_64 — ultrafast-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 27.222 | 37.62 | 19.142 | 53.49 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 27.261 | 37.56 | 16.047 | 63.81 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 24.060 | 42.56 | 14.815 | 69.12 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 23.906 | 42.83 | 15.148 | 67.60 | 2367.1 | 231% | measured |

### linux-x86_64 — veryslow-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1169.569 | 0.88 | 83.214 | 12.31 | 1687.9 | 165% | measured |
| cpu | intra | 37471 | 461.235 | 2.22 | 89.808 | 11.40 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1059.490 | 0.97 | 78.348 | 13.07 | 1710.5 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### linux-x86_64 — veryslow-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1643.095 | 0.62 | 90.829 | 11.27 | 1688.4 | 165% | measured |
| cpu | intra | 37471 | 641.446 | 1.60 | 97.889 | 10.46 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1470.293 | 0.70 | 85.501 | 11.98 | 1711.2 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### macos-aarch64 — faster-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 170.769 | 6.00 | 111.951 | 9.15 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 132.935 | 7.70 | 158.686 | 6.45 | 1619.9 | 158% | measured |
| cpu | chroma | 24981 | 162.491 | 6.30 | 96.426 | 10.62 | 1768.1 | 173% | measured |
| cpu | intra+chroma | 24981 | 113.445 | 9.03 | 140.140 | 7.31 | 1597.9 | 156% | measured |

### macos-aarch64 — faster-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 164.269 | 6.23 | 98.713 | 10.37 | 1740.7 | 170% | measured |
| cpu | intra | 37471 | 122.142 | 8.38 | 149.135 | 6.87 | 1619.9 | 158% | measured |
| cpu | chroma | 24981 | 138.950 | 7.37 | 84.039 | 12.18 | 1768.0 | 173% | measured |
| cpu | intra+chroma | 24981 | 100.997 | 10.14 | 139.262 | 7.35 | 1597.6 | 156% | measured |

### macos-aarch64 — ultrafast-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 43.889 | 23.33 | 49.207 | 20.81 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 33.777 | 30.32 | 37.789 | 27.10 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 41.981 | 24.39 | 38.045 | 26.92 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 35.746 | 28.65 | 34.667 | 29.54 | 2367.1 | 231% | measured |

### macos-aarch64 — ultrafast-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 39.815 | 25.72 | 47.272 | 21.66 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 34.192 | 29.95 | 34.805 | 29.42 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 37.738 | 27.13 | 44.971 | 22.77 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 33.744 | 30.35 | 33.571 | 30.50 | 2367.1 | 231% | measured |

### macos-aarch64 — veryslow-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1483.973 | 0.69 | 130.122 | 7.87 | 1687.7 | 165% | measured |
| cpu | intra | 37471 | 708.366 | 1.45 | 137.986 | 7.42 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1349.654 | 0.76 | 117.374 | 8.72 | 1711.0 | 167% | measured |
| cpu | intra+chroma | 24981 | 691.842 | 1.48 | 149.878 | 6.83 | 1630.3 | 159% | measured |

### macos-aarch64 — veryslow-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1714.073 | 0.60 | 136.990 | 7.47 | 1688.2 | 165% | measured |
| cpu | intra | 37471 | 747.748 | 1.37 | 133.709 | 7.66 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1552.888 | 0.66 | 120.912 | 8.47 | 1710.4 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### windows-x86_64 — faster-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 118.514 | 8.64 | 62.601 | 16.36 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 78.412 | 13.06 | 91.079 | 11.24 | 1626.6 | 159% | measured |
| cpu | chroma | 24981 | 101.802 | 10.06 | 61.290 | 16.71 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 73.148 | 14.00 | 99.280 | 10.31 | 1601.8 | 156% | measured |

### windows-x86_64 — faster-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 117.418 | 8.72 | 62.752 | 16.32 | 1747.8 | 171% | measured |
| cpu | intra | 37471 | 82.562 | 12.40 | 91.645 | 11.17 | 1626.7 | 159% | measured |
| cpu | chroma | 24981 | 101.713 | 10.07 | 61.386 | 16.68 | 1770.9 | 173% | measured |
| cpu | intra+chroma | 24981 | 73.587 | 13.92 | 96.750 | 10.58 | 1601.8 | 156% | measured |

### windows-x86_64 — ultrafast-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 20.244 | 50.58 | 19.637 | 52.15 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 18.423 | 55.58 | 15.686 | 65.28 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 16.408 | 62.41 | 14.871 | 68.86 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 15.669 | 65.35 | 15.176 | 67.47 | 2367.1 | 231% | measured |

### windows-x86_64 — ultrafast-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 14.030 | 72.99 | 14.489 | 70.67 | 2038.2 | 199% | measured |
| cpu | intra | 37471 | 11.932 | 85.82 | 12.491 | 81.98 | 2198.7 | 215% | measured |
| cpu | chroma | 24981 | 12.753 | 80.29 | 10.088 | 101.51 | 2199.8 | 215% | measured |
| cpu | intra+chroma | 24981 | 12.232 | 83.71 | 10.520 | 97.34 | 2367.1 | 231% | measured |

### windows-x86_64 — veryslow-block12

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 930.967 | 1.10 | 58.653 | 17.46 | 1687.3 | 165% | measured |
| cpu | intra | 37471 | 375.808 | 2.72 | 65.472 | 15.64 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 836.374 | 1.22 | 58.093 | 17.63 | 1710.0 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |

### windows-x86_64 — veryslow-block8

| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s | MP4 MB | MP4 vs payload | Result |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| cpu | base | 37471 | 1677.403 | 0.61 | 86.373 | 11.86 | 1688.4 | 165% | measured |
| cpu | intra | 37471 | 671.999 | 1.52 | 94.256 | 10.86 | 1636.7 | 160% | measured |
| cpu | chroma | 24981 | 1488.467 | 0.69 | 84.149 | 12.17 | 1710.6 | 167% | measured |
| cpu | intra+chroma | - | - | - | - | - | - | - | failed |
