//! Subtitle export formats: SRT, VTT, ASS, LRC.

use serde_json::Value;

fn srt_ts(sec: f64) -> String {
    let cs = (sec * 100.0).round() as u64;
    let h = cs / 360000;
    let m = (cs / 6000) % 60;
    let s = (cs / 100) % 60;
    let c = cs % 100;
    format!("{h:02}:{m:02}:{s:02},{c:02}")
}

fn vtt_ts(sec: f64) -> String {
    srt_ts(sec).replacen(',', ".", 1)
}

fn ass_ts(sec: f64) -> String {
    let cs = (sec * 100.0).round() as u64;
    let h = cs / 360000;
    let m = (cs / 6000) % 60;
    let s = (cs / 100) % 60;
    let c = cs % 100;
    format!("{h}:{m:02}:{s:02}.{c:02}")
}

fn lrc_ts(sec: f64) -> String {
    let cs = (sec * 100.0).round() as u64;
    let m = cs / 6000;
    let s = (cs / 100) % 60;
    let c = cs % 100;
    format!("[{m:02}:{s:02}.{c:02}]")
}

fn segments(data: &Value) -> Vec<(f64, f64, String)> {
    data.get("segments")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let start = s.get("start")?.as_f64()?;
                    let end = s.get("end")?.as_f64()?;
                    let text = s.get("text")?.as_str()?.to_string();
                    let speaker = s.get("speaker").and_then(|v| v.as_str()).unwrap_or("");
                    let text = if speaker.is_empty() {
                        text
                    } else {
                        format!("{speaker}: {text}")
                    };
                    Some((start, end, text))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn to_srt(data: &Value) -> String {
    let mut out = String::new();
    for (i, (s, e, t)) in segments(data).iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, srt_ts(*s), srt_ts(*e), t));
    }
    out
}

pub fn to_vtt(data: &Value) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (s, e, t) in segments(data) {
        out.push_str(&format!("{} --> {}\n{}\n\n", vtt_ts(s), vtt_ts(e), t));
    }
    out
}

pub fn to_ass(data: &Value) -> String {
    let mut out = String::from(
        "[Script Info]\nTitle: auto-karaoke\nScriptType: v4.00+\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,1,0,0,0,100,100,0,0,1,3,1,2,40,40,60,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
    );
    for (s, e, t) in segments(data) {
        out.push_str(&format!("Dialogue: 0,{},{},Default,,0,0,0,,{}\n", ass_ts(s), ass_ts(e), t));
    }
    out
}

pub fn to_lrc(data: &Value) -> String {
    let mut out = String::new();
    for (s, _, t) in segments(data) {
        out.push_str(&format!("{}{}\n", lrc_ts(s), t));
    }
    out
}
