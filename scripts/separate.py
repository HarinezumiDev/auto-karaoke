#!/usr/bin/env python3
"""Neural stem separation runner for auto-karaoke.

Usage:
  python separate.py --input in.wav --outdir out/ --quality fast|balanced|high|maximum \
      --model_dir models/ --tmp_dir tmp/

Prints progress lines to stdout:  AK_PROGRESS {"progress": f, "stage": "..."}
Final line:                      AK_RESULT {"vocals": "...", "instrumental": "...", "stems": {...}}
"""

import argparse
import json
import os
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

# quality -> list of model filenames (audio-separator / UVR ecosystem).
# All models output vocal + instrumental stems.
MODELS = {
    "fast": ["MDX23C_D1581.ckpt"],
    "balanced": ["MDX23C-8KFFT-InstVoc_HQ.ckpt"],
    "high": ["model_bs_roformer_ep_317_sdr_12.9755.ckpt"],
    "maximum": [
        "model_bs_roformer_ep_317_sdr_12.9755.ckpt",
        "MDX23C-8KFFT-InstVoc_HQ.ckpt",
    ],
}


# Current progress window: emit() sets [p0, p1) so stderr tqdm percentages
# (model/HF downloads) map onto the real overall job progress.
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
    """Forward stderr while translating tqdm 'NN%' redraws into AK_PROGRESS.

    audio-separator / huggingface_hub draw download progress on stderr; without
    this the job bar sits dead for minutes during first-run downloads.
    """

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


def stem_kind(name: str) -> str | None:
    """Map a separator output stem name to canonical kind."""
    n = name.lower()
    n = re.sub(r"[()\[\]{}\s_\-]+", " ", n)
    if "vocal" in n:
        return "vocals"
    if "inst" in n or "karaoke" in n or "music" in n:
        return "instrumental"
    if "drum" in n:
        return "drums"
    if "bass" in n:
        return "bass"
    if "other" in n:
        return "other"
    return None


def normalize_outputs(outputs: dict) -> dict:
    """outputs: {stem_name: path} -> {kind: path} (first wins for dupes)."""
    result = {}
    for name, path in outputs.items():
        kind = stem_kind(str(name))
        if kind and kind not in result:
            result[kind] = path
    return result


def run_separator(input_path: str, model: str, model_dir: str, work_dir: Path,
                  base: float, span: float) -> dict:
    from audio_separator.separator import Separator

    sep = Separator(
        log_level=30,  # WARNING: keep stdout clean for AK_PROGRESS lines
        model_file_dir=model_dir,
        output_dir=str(work_dir),
        output_format="wav",
    )
    cached = (Path(model_dir) / model).is_file() or any(
        p.name.startswith(model) or model in p.name
        for p in Path(model_dir).iterdir()
    ) if Path(model_dir).is_dir() else False
    emit(base, f"{'loading' if cached else 'downloading'} model {model}")
    sep.load_model(model_filename=model)
    emit(base + span * 0.45, f"model {model} loaded")
    raw = sep.separate(input_path)

    # audio-separator may return bare filenames relative to output_dir.
    def resolve(p) -> str:
        path = Path(str(p))
        if path.is_file():
            return str(path)
        for base in (Path(work_dir), Path.cwd()):
            cand = base / path.name
            if cand.is_file():
                return str(cand)
        return str(path)

    # Newer audio-separator returns a list of output paths; older returned a dict.
    if isinstance(raw, dict):
        return {str(k): resolve(v) for k, v in raw.items()}
    return {Path(str(p)).stem: resolve(p) for p in raw}


def resample_to_48k(src: str, dst: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
            "-i", src,
            "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le",
            str(dst),
        ],
        check=True,
    )


def average_pair(a: str, b: str, dst: Path) -> None:
    """Average two stereo wavs (50/50) via ffmpeg amerge+pan."""
    dst.parent.mkdir(parents=True, exist_ok=True)
    fc = (
        "[0:a]aformat=channel_layouts=stereo[a];"
        "[1:a]aformat=channel_layouts=stereo[b];"
        "[a][b]amerge=inputs=2,"
        "pan=stereo|c0=0.5*c0+0.5*c2|c1=0.5*c1+0.5*c3"
    )
    subprocess.run(
        [
            "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
            "-i", a, "-i", b,
            "-filter_complex", fc,
            "-ar", "48000", "-c:a", "pcm_s16le",
            str(dst),
        ],
        check=True,
    )


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--input", required=True)
    ap.add_argument("--outdir", required=True)
    ap.add_argument("--quality", required=True, choices=list(MODELS.keys()))
    ap.add_argument("--model_dir", required=True)
    ap.add_argument("--tmp_dir", required=True)
    args = ap.parse_args()

    outdir = Path(args.outdir)
    tmp = Path(args.tmp_dir)
    outdir.mkdir(parents=True, exist_ok=True)
    tmp.mkdir(parents=True, exist_ok=True)

    sys.stderr = _StderrTee()

    # Heartbeat: long inference emits no percent — report real elapsed time.
    def heartbeat():
        t0 = time.time()
        while True:
            time.sleep(20)
            _raw(_CUR["hold"], f"{_CUR['stage']} — {int(time.time() - t0)}s elapsed")

    threading.Thread(target=heartbeat, daemon=True).start()

    models = MODELS[args.quality]
    per_model = []  # list of normalized {kind: path}
    n = len(models)

    for i, model in enumerate(models):
        base = 0.15 + 0.65 * (i / n)
        span = 0.65 / n
        work = tmp / f"m{i}"
        work.mkdir(parents=True, exist_ok=True)
        try:
            outputs = run_separator(args.input, model, args.model_dir, work, base, span)
        except Exception as e:
            emit(base, f"model {model} failed: {e}")
            return 2
        norm = normalize_outputs(outputs)
        emit(base + span * 0.9, f"model {model} done")
        if "vocals" not in norm or "instrumental" not in norm:
            emit(base, f"model {model} missing stems: {sorted(norm)}")
            return 3
        per_model.append(norm)

    emit(0.85, "combining stems")

    final = {}
    stem_files = {}
    for kind in ("vocals", "instrumental"):
        paths = [pm[kind] for pm in per_model]
        dst = outdir / f"{kind}.wav"
        if len(paths) == 1:
            resample_to_48k(paths[0], dst)
        else:
            # pairwise average
            acc = paths[0]
            for j, p in enumerate(paths[1:], start=1):
                tmp_pair = tmp / f"avg_{kind}_{j}.wav"
                average_pair(acc, p, tmp_pair)
                acc = str(tmp_pair)
            resample_to_48k(acc, dst)
        stem_files[kind] = str(dst)
        final[kind] = str(dst)

    # Extra stems from first model (drums/bass/other) if present.
    for kind in ("drums", "bass", "other"):
        if kind in per_model[0]:
            dst = outdir / f"{kind}.wav"
            resample_to_48k(per_model[0][kind], dst)
            stem_files[kind] = str(dst)

    emit(0.98, "done")
    emit_result(vocals=final["vocals"], instrumental=final["instrumental"], stems=stem_files)
    return 0


if __name__ == "__main__":
    sys.exit(main())
