# Codec test files

Tiny files made with ffmpeg (used only as a test tool) from its built-in test pattern and a sine tone; the test
`codec_fixtures_match_the_reference_decodes` (src/app/export.rs) decodes each with Tiephoid's own decoders.

- Video, 128x72, 10 frames: `testsrc2` as H.264 (High, B-frames), HEVC, AV1, VP9 and VP8. `expected.txt` holds the
  frame count and an FNV-1a 64 hash of ffmpeg's own decode (yuv420p); Tiephoid's must be identical.
- Sound, 0.2 s 440 Hz stereo 48 kHz: AAC (in MP4 and MOV), MP3, FLAC (also in MKV), ALAC (M4A and CAF), Opus, Vorbis, AC-3, E-AC-3; `<file>.ref.s16` is ffmpeg's
  decode (16-bit stereo). FLAC and ALAC must match exactly, the lossy ones within 40 dB.
- Motion JPEG with uncompressed sound, 0.4 s: `mjpeg.avi`, `mjpeg.mov` (test `the_fixtures_play`, src/media/mjpeg.rs).
- MPEG-2 (interlaced, in a disc file) and MPEG-1 (raw): `mpeg2.vob`, `mpeg1.m1v`; `<file>.ref.yuv` is ffmpeg's decode of the
  first 5 pictures (test `pictures_match_the_reference`, src/media/mpeg_ps.rs: rounding apart, the standard leaves it open).
- H.264 with key frames at 0 and 1 s in a transport stream: `h264.ts` (src/platform/hwdec.rs, seeking).

Remake (in this folder):

```sh
V="-f lavfi -i testsrc2=s=128x72:r=25:d=0.4"
ffmpeg $V -c:v libx264 -profile:v high -bf 2 -pix_fmt yuv420p h264.mp4
ffmpeg $V -c:v libx265 -pix_fmt yuv420p hevc.mp4
ffmpeg $V -c:v libaom-av1 -cpu-used 8 -pix_fmt yuv420p av1.mkv
ffmpeg $V -c:v libvpx-vp9 -deadline realtime -pix_fmt yuv420p vp9.webm
ffmpeg $V -c:v libvpx -b:v 300k -auto-alt-ref 1 -lag-in-frames 5 -pix_fmt yuv420p vp8.webm
A="-f lavfi -i sine=f=440:r=48000:d=0.2,aformat=channel_layouts=stereo"
ffmpeg $A -c:a aac -b:a 128k aac.m4a   (and aac.mov: its details are one box further in);  ffmpeg $A -c:a libmp3lame -b:a 128k mp3.mp3;  ffmpeg $A -c:a flac flac.flac   (and flac.mkv)
ffmpeg $A -c:a alac -sample_fmt s16p alac.m4a;  ffmpeg -i alac.m4a -c copy alac.caf
ffmpeg $A -c:a libopus -b:a 96k opus.webm;  ffmpeg $A -c:a libvorbis vorbis.webm
ffmpeg $A -c:a ac3 ac3.mkv;  ffmpeg $A -c:a eac3 eac3.mkv
ffmpeg $V -f lavfi -i "sine=f=440:r=48000:d=0.4,aformat=channel_layouts=stereo" -c:v mjpeg -pix_fmt yuvj422p -q:v 3 \
  -c:a pcm_s16le -fflags +bitexact -flags:v +bitexact mjpeg.avi   (and mjpeg.mov)
ffmpeg -f lavfi -i testsrc2=s=128x96:r=25:d=2 -f lavfi -i sine=d=2:r=48000 -c:v mpeg2video -b:v 400k -g 10 -bf 2 \
  -flags +ildct+ilme+bitexact -alternate_scan 1 -intra_vlc 1 -aspect 16:9 -c:a ac3 -b:a 96k -f vob mpeg2.vob
ffmpeg $V -c:v mpeg1video -b:v 300k -bf 2 mpeg1.m1v
#   references: ffmpeg -idct faani -i <file> -frames:v 5 -f rawvideo -pix_fmt yuv420p <file>.ref.yuv
ffmpeg -f lavfi -i testsrc2=s=352x288:r=25:d=2 -f lavfi -i sine=d=2:r=48000 -pix_fmt yuv420p -c:v libx264 -crf 38 -g 25 \
  -keyint_min 25 -sc_threshold 0 -bf 2 -flags +bitexact -c:a aac -b:a 32k -f mpegts h264.ts
# picture and sound together (the media cache's one-read test):
ffmpeg $V2 $A2 -c:v libx264 -g 10 -pix_fmt yuv420p -c:a aac -b:a 64k av_aac.mp4   (and av_aac.mkv)
#   V2/A2 = V/A above with d=2
# 4 s two-tone sweeps in MKV (packet-at-a-time decoding across chunk boundaries):
#   A3='-f lavfi -i aevalsrc=0.4*sin(2*PI*(200+300*t)*t)|0.4*sin(2*PI*(900-100*t)*t):s=48000:d=4'
#   long_opus.mkv libopus 32k, long_vorbis.mkv libvorbis -q:a 0, long_ac3.mkv ac3 96k,
#   long_eac3.mkv eac3 96k, long_mp3.mkv libmp3lame 64k
# references: ffmpeg -i <file> -f s16le -ac 2 -ar 48000 <file>.ref.s16
# video hashes: FNV-1a 64 over ffmpeg -i <file> -f rawvideo -pix_fmt yuv420p -
```
