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


def emit(progress, stage, **extra):
    payload = {"progress": progress, "stage": stage}
    payload.update(extra)
    print("AK_PROGRESS " + json.dumps(payload), flush=True)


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


def run_separator(input_path: str, model: str, model_dir: str, work_dir: Path) -> dict:
    from audio_separator.separator import Separator

    sep = Separator(
        log_level=30,  # WARNING: keep stdout clean for AK_PROGRESS lines
        model_file_dir=model_dir,
        output_dir=str(work_dir),
        output_format="wav",
    )
    sep.load_model(model_filename=model)
    outputs = sep.separate(input_path)
    return {str(k): str(v) for k, v in outputs.items()}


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

    models = MODELS[args.quality]
    per_model = []  # list of normalized {kind: path}
    n = len(models)

    for i, model in enumerate(models):
        base = 0.15 + 0.65 * (i / n)
        span = 0.65 / n
        emit(base, f"loading model {model}")
        work = tmp / f"m{i}"
        work.mkdir(parents=True, exist_ok=True)
        try:
            outputs = run_separator(args.input, model, args.model_dir, work)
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
