#!/usr/bin/env python3
"""Transcribe vocals stem into timed subtitles (auto-subtitles for auto-karaoke).

Usage:
  python transcribe.py --input vocals.wav --out subtitles.json \
      --model small --device cuda --diarize

Prints: AK_PROGRESS {"progress": f, "stage": "..."}
Final:  AK_RESULT {"segments": N, "speakers": M, "file": "..."}
Output JSON: {"segments": [{"start": s, "end": e, "text": "...", "speaker": "SPEAKER_00"?}],
              "words": [{"start","end","text","speaker"?}]?}
"""

import argparse
import json
import os
import re
import sys
import threading
import time
from pathlib import Path


# Current progress window: emit() sets [p0, p1) so stderr tqdm percentages
# (HF model downloads) map onto the real overall job progress.
_CUR = {"p0": 0.0, "p1": 0.98, "stage": "working", "hold": 0.0}


def _raw(progress, stage, **extra):
    payload = {"progress": progress, "stage": stage}
    payload.update(extra)
    print("AK_PROGRESS " + json.dumps(payload), flush=True)


def emit(progress, stage, **extra):
    _raw(progress, stage, **extra)
    _CUR["p0"] = progress
    _CUR["p1"] = min(progress + 0.3, 0.98)
    _CUR["stage"] = stage
    _CUR["hold"] = progress


class _StderrTee:
    """Forward stderr while translating tqdm 'NN%' redraws into AK_PROGRESS."""

    def __init__(self):
        self._real = sys.stderr
        self._tail = ""

    def write(self, s):
        self._real.write(s)
        self._real.flush()
        self._tail = (self._tail + s)[-2048:]
        m = re.findall(r"(\d{1,3})%\s*\|", self._tail)
        if m:
            pct = min(100, int(m[-1])) / 100.0
            prog = _CUR["p0"] + (_CUR["p1"] - _CUR["p0"]) * pct
            _raw(prog, f"{_CUR['stage']} — {int(pct * 100)}%")
        return len(s)

    def flush(self):
        self._real.flush()


def emit_result(**kw):
    print("AK_RESULT " + json.dumps(kw), flush=True)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--input", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--model", default="small")
    ap.add_argument("--device", default="auto", choices=["auto", "cpu", "cuda"])
    ap.add_argument("--compute", default="auto", choices=["auto", "int8", "float16", "float32"])
    ap.add_argument("--diarize", action="store_true")
    ap.add_argument("--language", default=None)
    args = ap.parse_args()

    sys.stderr = _StderrTee()

    def heartbeat():
        t0 = time.time()
        while True:
            time.sleep(20)
            _raw(_CUR["hold"], f"{_CUR['stage']} — {int(time.time() - t0)}s elapsed")

    threading.Thread(target=heartbeat, daemon=True).start()

    try:
        from faster_whisper import WhisperModel
    except ImportError:
        emit(0, "error", error="faster-whisper not installed")
        return 2

    device = args.device
    if device == "auto":
        try:
            import torch
            device = "cuda" if torch.cuda.is_available() else "cpu"
        except Exception:
            device = "cpu"

    compute = args.compute
    if compute == "auto":
        compute = "float16" if device == "cuda" else "int8"

    emit(0.05, f"loading whisper {args.model} on {device}")
    model = WhisperModel(args.model, device=device, compute_type=compute)

    emit(0.15, "transcribing")
    segments, info = model.transcribe(
        args.input,
        language=args.language,
        word_timestamps=True,
        vad_filter=True,
    )

    seg_list = []
    word_list = []
    for seg in segments:
        seg_list.append({
            "start": round(seg.start, 3),
            "end": round(seg.end, 3),
            "text": seg.text.strip(),
        })
        if seg.words:
            for w in seg.words:
                word_list.append({
                    "start": round(w.start, 3),
                    "end": round(w.end, 3),
                    "text": w.word.strip(),
                })
        emit(min(0.15 + 0.7 * (seg.end / max(info.duration, 0.1)), 0.85), "transcribing")

    speakers = []
    if args.diarize:
        speakers = diarize(args.input, seg_list, word_list)

    out = {
        "model": args.model,
        "device": device,
        "language": info.language,
        "duration": info.duration,
        "segments": seg_list,
        "words": word_list,
        "speakers": speakers,
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(out, ensure_ascii=False, indent=1))

    emit(0.98, "done")
    emit_result(segments=len(seg_list), words=len(word_list), speakers=len(speakers), file=args.out)
    return 0


def diarize(audio_path: str, segments: list, words: list) -> list:
    """Speaker diarization via pyannote.audio. Requires HF_TOKEN env var.

    Returns list of speaker labels; assigns 'speaker' to segments/words in place.
    """
    if not os.environ.get("HF_TOKEN"):
        print("AK_PROGRESS " + json.dumps({"progress": 0.9, "stage": "diarize skipped: HF_TOKEN not set"}), flush=True)
        return []
    try:
        from pyannote.audio import Pipeline
    except ImportError:
        print("AK_PROGRESS " + json.dumps({"progress": 0.9, "stage": "diarize skipped: pyannote not installed"}), flush=True)
        return []

    emit(0.86, "diarizing speakers")
    try:
        pipeline = Pipeline.from_pretrained(
            "pyannote/speaker-diarization-3.1",
            use_auth_token=os.environ["HF_TOKEN"],
        )
        diarization = pipeline(audio_path)
    except Exception as e:
        print("AK_PROGRESS " + json.dumps({"progress": 0.9, "stage": f"diarize failed: {e}"}), flush=True)
        return []

    # Build speaker turns: [(start, end, speaker)]
    turns = []
    for turn, _, speaker in diarization.itertracks(yield_label=True):
        turns.append((turn.start, turn.end, speaker))
    if not turns:
        return []

    def speaker_at(t: float) -> str | None:
        best, best_ov = None, 0.0
        for s, e, sp in turns:
            ov = min(e, t + 0.05) - max(s, t - 0.05)
            if ov > best_ov:
                best, best_ov = sp, ov
        return best

    speakers = sorted({sp for _, _, sp in turns})
    for seg in segments:
        mid = (seg["start"] + seg["end"]) / 2
        seg["speaker"] = speaker_at(mid)
    for w in words:
        mid = (w["start"] + w["end"]) / 2
        w["speaker"] = speaker_at(mid)
    return speakers


if __name__ == "__main__":
    sys.exit(main())
