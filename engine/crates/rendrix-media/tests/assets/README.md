# Media test fixtures

Small real-world-shaped files committed so CI can test the decode path without an encoder on
the build machine. Every file is 1–13 KB; regenerate them with the commands below (ffmpeg 9).

## Video (`video/`)

All clips are 128×96 H.264 High profile, 10 fps, encoded with B-frames so `ctts` is present.

```sh
# 12 frames, each 20 luma steps brighter than the last: proves presentation order (B-frames).
ffmpeg -f lavfi -i "color=c=black:s=128x96:r=10:d=1.2,format=yuv420p,geq=lum='20*N':cb=128:cr=128" \
  -c:v libx264 -profile:v high -bf 3 -g 6 -crf 20 -pix_fmt yuv420p ramp_bframes.mp4

# Red top-left / blue bottom-right quadrants, turned by the track matrix (90° and 270°).
ffmpeg -f lavfi -i "color=c=0x808080:s=128x96:r=10:d=0.6,drawbox=x=0:y=0:w=64:h=48:c=red:t=fill,drawbox=x=64:y=48:w=64:h=48:c=blue:t=fill" \
  -c:v libx264 -bf 2 -g 3 -crf 20 -pix_fmt yuv420p rot_src.mp4
ffmpeg -display_rotation 90  -i rot_src.mp4 -c copy rotated.mp4
ffmpeg -display_rotation 270 -i rot_src.mp4 -c copy rotated270.mp4

# Red left half, sample aspect ratio 2:1 (`tkhd` states 256×96 for a 128×96 picture).
ffmpeg -f lavfi -i "color=c=0x808080:s=128x96:r=10:d=0.6,drawbox=x=0:y=0:w=64:h=96:c=red:t=fill" \
  -vf setsar=2/1 -c:v libx264 -bf 2 -g 3 -crf 20 -pix_fmt yuv420p anamorphic.mp4
```

The expected display geometry was cross-checked against ffmpeg's own autorotation output
(`ffmpeg -i rotated.mp4 -frames:v 1 frame.png`: red at the bottom-left, blue at the top-right).

## Audio (`audio/`)

Half a second at 22 050 Hz mono: silence, a 0.8-amplitude 440 Hz tone from 0.15 s to 0.35 s, then
silence. The bursts make a seek's landing point testable (silent before 0.15 s, sounding after it)
without depending on waveform phase.

```sh
SRC="aevalsrc='0.8*sin(2*PI*440*t)*between(t,0.15,0.35)':s=22050:d=0.5"
ffmpeg -f lavfi -i "$SRC" -ac 1 -c:a libmp3lame -b:a 48k tone.mp3
ffmpeg -f lavfi -i "$SRC" -ac 1 -c:a aac        -b:a 48k tone.m4a
ffmpeg -f lavfi -i "$SRC" -ac 1 -c:a flac -compression_level 8 tone.flac
ffmpeg -f lavfi -i "$SRC" -ac 1 -c:a libvorbis -q:a 1   tone.ogg
```
