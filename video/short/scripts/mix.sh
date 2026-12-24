#!/bin/sh
# Voice on top, music ducks under it, everything lands around -14 LUFS (what Shorts plays at).
set -e
cd "$(dirname "$0")/.."
node scripts/score.mjs
ffmpeg -v error -y -i public/audio/voice.mp3 -i public/audio/music.wav -i public/audio/sfx.wav -filter_complex "
[0:a]aresample=48000,highpass=f=80,acompressor=threshold=-24dB:ratio=3:attack=5:release=80,volume=9dB,apad,atrim=0:30.5,asplit=2[v][key];
[1:a]aresample=48000,volume=-9dB[m];[m][key]sidechaincompress=threshold=0.05:ratio=4:attack=10:release=220[md];
[2:a]aresample=48000,volume=-8dB[s];
[v][md][s]amix=inputs=3:normalize=0,volume=4dB,alimiter=limit=0.84:level=false,atrim=0:30.5,aformat=channel_layouts=stereo[a]" -map "[a]" public/audio/mix.wav
ffmpeg -hide_banner -i public/audio/mix.wav -af ebur128=peak=true:framelog=quiet -f null - 2>&1 | grep -E "I:|Peak:"
