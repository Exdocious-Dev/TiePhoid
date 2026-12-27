// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Merging two people's saves of one project: the version both started from
//! (`base`), the other person's save (`theirs`) and yours (`mine`). Changes
//! only one side made are taken; the same change on both sides counts once;
//! different changes to the same records are a conflict (no merge: the save
//! asks to keep both / replace / open theirs instead).
//!
//! Project files are one record per line, so this is a line merge (diff3),
//! with what the format needs on top:
//! - the header and the `view` line (zoom, scroll, playhead) are yours;
//! - tracks are referred to by position, so the tracks must be the same in
//!   all three (else no merge);
//! - new ids (clips, media, link groups, highlights) handed out on both sides
//!   from the same counter are renumbered on your side.

use std::collections::{HashMap, HashSet};

/// The id fields per record kind (all ids come from one counter).
fn id_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "clip" => &["id", "media", "link", "hl"],
        "media" | "highlight" => &["id"],
        "stream" => &["media"],
        _ => &[],
    }
}

/// The ids a version defines (clip, media, highlight and link-group ids).
fn defined_ids(lines: &[&str]) -> HashSet<u64> {
    let mut v = HashSet::new();
    for l in lines {
        let mut it = l.split('\t');
        let kind = it.next().unwrap_or("");
        let keys: &[&str] = match kind {
            "clip" => &["id", "link"],
            "media" | "highlight" => &["id"],
            _ => continue,
        };
        for kv in it {
            if let Some((k, val)) = kv.split_once('=') {
                if keys.contains(&k) {
                    if let Ok(n) = val.parse::<u64>() {
                        if n != 0 {
                            v.insert(n);
                        }
                    }
                }
            }
        }
    }
    v
}

/// `line` with its id fields mapped (unmapped ids stay); None when a mapped id
/// is also inside a highlight copy reference (not safe to renumber).
fn remap(line: &str, map: &HashMap<u64, u64>) -> Option<String> {
    let mut it = line.split('\t');
    let kind = it.next().unwrap_or("");
    let keys = id_keys(kind);
    let mut out = kind.to_string();
    for kv in it {
        out.push('\t');
        match kv.split_once('=') {
            Some((k, val)) if keys.contains(&k) => match val.parse::<u64>().ok().and_then(|n| map.get(&n)) {
                Some(n) => out.push_str(&format!("{k}={n}")),
                None => out.push_str(kv),
            },
            Some(("hlcopy", val)) => {
                if val.split(':').filter_map(|p| p.parse::<u64>().ok()).any(|n| map.contains_key(&n)) {
                    return None;
                }
                out.push_str(kv);
            }
            _ => out.push_str(kv),
        }
    }
    Some(out)
}

/// Pairs (i in a, j in b) of a longest common subsequence of lines.
fn lcs(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    // Common start and end first (usually nearly everything).
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut pairs: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    if !am.is_empty() && !bm.is_empty() {
        let (n, m) = (am.len(), bm.len());
        // Table of LCS lengths of the suffixes.
        let mut t = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * (m + 1) + j] = if am[i] == bm[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if am[i] == bm[j] {
                pairs.push((pre + i, pre + j));
                i += 1;
                j += 1;
            } else if t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.extend((0..suf).map(|k| (a.len() - suf + k, b.len() - suf + k)));
    pairs
}

/// diff3 of line lists: the merged lines, or the number of conflicting places.
fn diff3<'a>(base: &[&'a str], theirs: &[&'a str], mine: &[&'a str]) -> Result<Vec<&'a str>, usize> {
    let bt: HashMap<usize, usize> = lcs(base, theirs).into_iter().collect();
    let bm: HashMap<usize, usize> = lcs(base, mine).into_iter().collect();
    // Base lines unchanged on both sides keep everything around them in step.
    let mut sync: Vec<(usize, usize, usize)> = (0..base.len()).filter_map(|i| Some((i, *bt.get(&i)?, *bm.get(&i)?))).collect();
    sync.push((base.len(), theirs.len(), mine.len()));
    let mut out = Vec::new();
    let mut conflicts = 0;
    let (mut b0, mut t0, mut m0) = (0, 0, 0);
    for (b1, t1, m1) in sync {
        // Each side's lines between this sync point and the last must keep order.
        if t1 < t0 || m1 < m0 {
            conflicts += 1;
            continue;
        }
        let (bc, tc, mc) = (&base[b0..b1], &theirs[t0..t1], &mine[m0..m1]);
        if tc == bc {
            out.extend_from_slice(mc);
        } else if mc == bc || mc == tc {
            out.extend_from_slice(tc);
        } else if bc.is_empty() {
            // Both only added records here: theirs, then yours.
            out.extend_from_slice(tc);
            out.extend_from_slice(mc);
        } else {
            conflicts += 1;
        }
        if b1 < base.len() {
            out.push(base[b1]);
        }
        (b0, t0, m0) = (b1 + 1, t1 + 1, m1 + 1);
    }
    if conflicts > 0 { Err(conflicts) } else { Ok(out) }
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// Both saves in one project text, or why they can't be merged.
pub fn merge(base: &str, theirs: &str, mine: &str) -> Result<String, String> {
    let split = |s: &'_ str| -> (String, Vec<String>, Option<String>) {
        let mut ls = s.lines().filter(|l| !l.trim().is_empty());
        let head = ls.next().unwrap_or("").to_string();
        let mut body = Vec::new();
        let mut view = None;
        for l in ls {
            if l.starts_with("view\t") || l == "view" {
                view = Some(l.to_string());
            } else {
                body.push(l.to_string());
            }
        }
        (head, body, view)
    };
    let (_, b, _) = split(base);
    let (_, t, _) = split(theirs);
    let (head, m, view) = split(mine);
    if head.is_empty() {
        return Err("your version is empty".into());
    }
    // (A channel's own number, `cid`, is added to older projects as they open: not a change.)
    let tracks = |v: &[String]| v.iter().filter(|l| l.starts_with("track\t")).map(|l| l.split('\t').filter(|f| !f.starts_with("cid=")).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>();
    if tracks(&b) != tracks(&t) || tracks(&b) != tracks(&m) {
        return Err("the channels were changed".into());
    }
    let (br, tr) = (refs(&b), refs(&t));
    // Ids new on both sides: yours renumbered above every id in use.
    let base_ids = defined_ids(&br);
    let their_new: HashSet<u64> = defined_ids(&tr).difference(&base_ids).copied().collect();
    let my_ids = defined_ids(&refs(&m));
    let clash: Vec<u64> = {
        let mut c: Vec<u64> = my_ids.difference(&base_ids).filter(|i| their_new.contains(i)).copied().collect();
        c.sort_unstable();
        c
    };
    let m: Vec<String> = if clash.is_empty() {
        m
    } else {
        let mut next = base_ids.iter().chain(&their_new).chain(&my_ids).copied().max().unwrap_or(0);
        let map: HashMap<u64, u64> = clash
            .iter()
            .map(|&i| {
                next += 1;
                (i, next)
            })
            .collect();
        m.iter().map(|l| remap(l, &map)).collect::<Option<Vec<_>>>().ok_or("new highlights on both sides")?
    };
    let merged = diff3(&br, &tr, &refs(&m)).map_err(|n| if n == 1 { "you both changed the same part".to_string() } else { format!("you both changed the same parts ({n} places)") })?;
    let mut out = head;
    out.push('\n');
    for l in merged {
        out.push_str(l);
        out.push('\n');
    }
    if let Some(v) = view {
        out.push_str(&v);
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "tiephoid-project\tversion=1";

    fn doc(lines: &[&str]) -> String {
        let mut s = format!("{HEAD}\ntrack\tname=V1\n");
        for l in lines {
            s.push_str(l);
            s.push('\n');
        }
        s
    }

    #[test]
    fn changes_in_different_places_are_both_kept() {
        let base = doc(&["clip\tid=1\tstart=0", "clip\tid=2\tstart=5", "marker\tt=1\tname=a", "view\tnext_id=2"]);
        let theirs = doc(&["clip\tid=1\tstart=0.5", "clip\tid=2\tstart=5", "marker\tt=1\tname=a", "view\tnext_id=2"]);
        let mine = doc(&["clip\tid=1\tstart=0", "clip\tid=2\tstart=5", "marker\tt=1\tname=a", "marker\tt=9\tname=mine", "view\tnext_id=2\tzoom=9"]);
        let m = merge(&base, &theirs, &mine).unwrap();
        assert!(m.contains("clip\tid=1\tstart=0.5") && m.contains("name=mine") && m.ends_with("view\tnext_id=2\tzoom=9\n"), "{m}");
    }

    #[test]
    fn the_same_record_changed_both_ways_is_a_conflict() {
        let base = doc(&["clip\tid=1\tstart=0"]);
        let theirs = doc(&["clip\tid=1\tstart=1"]);
        let mine = doc(&["clip\tid=1\tstart=2"]);
        assert!(merge(&base, &theirs, &mine).unwrap_err().contains("same part"));
        // The same change on both sides is fine.
        assert!(merge(&base, &theirs, &theirs).is_ok());
    }

    #[test]
    fn new_clips_on_both_sides_get_their_own_ids() {
        let base = doc(&["media\tid=1\tpath=a", "clip\tid=2\tmedia=1\tlink=0", "view\tnext_id=2"]);
        let theirs = doc(&["media\tid=1\tpath=a", "clip\tid=2\tmedia=1\tlink=0", "clip\tid=3\tmedia=1\tlink=0\tstart=9", "view\tnext_id=3"]);
        let mine = doc(&["media\tid=1\tpath=a", "clip\tid=2\tmedia=1\tlink=0", "media\tid=3\tpath=b", "stream\tmedia=3\tindex=0", "clip\tid=4\tmedia=3\tlink=0", "view\tnext_id=4"]);
        let m = merge(&base, &theirs, &mine).unwrap();
        assert!(m.contains("clip\tid=3\tmedia=1\tlink=0\tstart=9"), "theirs kept: {m}");
        // Yours: media 3 -> 5 (clip 4 is new only on your side and keeps its id).
        assert!(m.contains("media\tid=5\tpath=b") && m.contains("stream\tmedia=5") && m.contains("clip\tid=4\tmedia=5"), "{m}");
    }

    #[test]
    fn changed_tracks_are_not_merged() {
        let base = doc(&["clip\tid=1"]);
        let theirs = format!("{HEAD}\ntrack\tname=V1\ntrack\tname=V2\nclip\tid=1\n");
        assert!(merge(&base, &theirs, &doc(&["clip\tid=1", "marker\tt=1"])).unwrap_err().contains("channels"));
    }
}
