//! Movavi Photo Manager 2027 catalog-wide workflows for LightCraft:
//! - `movavi.findDuplicates`: Catalog-wide exact (`content_hash` / `content_key`) and perceptual
//!   64-dimensional `cull::signature` near-duplicate photo cluster finder, with automatic best-shot
//!   keeper scoring (`rating`, `Flag::Pick`, megapixel count, and `cull::sharpness`), view filtering,
//!   and optional 1-click undoable `Flag::Reject` marking of redundant copies.
//! - `movavi.autoOrganizeAlbums`: Automatic `Date Events` & `GPS Places` album hierarchy organizer
//!   under a `"Movavi Auto-Albums"` folder, committed as a single undoable [`Op::Batch`].

use std::collections::{BTreeMap, BTreeSet};

use lightcraft_catalog::{Album, AlbumId, Flag, Op, Photo, PhotoId};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd};
use crate::media::{SourceLevel, content_key};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "movavi.findDuplicates",
            "Find Duplicate Photos",
            ["Photo"],
            None,
            "{similarity?: 0.5..=1.0 (0.94), filter?: bool (true), flagRejects?: bool (false)} → {clusters: [{keeper, duplicates, similarity}], duplicateCount, clusterCount}",
            always,
            run_find_duplicates
        ),
        cmd!(
            "movavi.autoOrganizeAlbums",
            "Auto-Organize Movavi Albums",
            ["Photo"],
            None,
            "{byDate?: bool (true), byPlaces?: bool (true), minPhotos?: int (1)} → {folderId, dateAlbums, placeAlbums, totalAlbumsCreated}",
            always,
            run_auto_organize_albums
        ),
    ]
}

struct MeasuredPhoto {
    id: PhotoId,
    key: String,
    hash: Option<String>,
    sig: Option<[f32; 64]>,
    score: f64,
}

fn keeper_score(photo: &Photo, sharpness: f32) -> f64 {
    let flag_bonus = match photo.flag {
        Flag::Pick => 1_000.0,
        Flag::None => 0.0,
        Flag::Reject => -1_000.0,
    };
    let rating_score = f64::from(photo.rating) * 150.0;
    let mp_score = (f64::from(photo.width) * f64::from(photo.height)) / 1_000_000.0;
    flag_bonus + rating_score + mp_score * 5.0 + f64::from(sharpness)
}

fn run_find_duplicates(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.findDuplicates";
    let threshold = match p.get("similarity") {
        None | Some(Value::Null) => 0.94_f32,
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite() && (0.50..=1.0).contains(x))
            .map(|x| x as f32)
            .ok_or_else(|| bad(CMD, "`similarity` must be a number in 0.5..=1.0"))?,
    };
    let apply_filter = p.get("filter").and_then(Value::as_bool).unwrap_or(true);
    let flag_rejects = p.get("flagRejects").and_then(Value::as_bool).unwrap_or(false);

    let library_ids: Vec<PhotoId> = s.catalog.photos().filter(|q| q.in_library()).map(|q| q.id).collect();
    let mut items = Vec::with_capacity(library_ids.len());
    for id in library_ids {
        let Some(photo) = s.catalog.photo(id).cloned() else { continue };
        let key = content_key(&photo);
        let mut sharp = photo.analysis.as_ref().map_or(0.0, |a| a.sharpness);
        let sig = if let Some(cached) = s.signatures.get(&key).copied() {
            Some(cached)
        } else if let Ok(src) = s.source_now(id, SourceLevel::Thumb) {
            let computed = lightcraft_pipeline::cull::signature(&src);
            if sharp <= 0.0 {
                sharp = lightcraft_pipeline::cull::sharpness(&src);
            }
            s.signatures.insert(key.clone(), computed);
            Some(computed)
        } else {
            None
        };
        let score = keeper_score(&photo, sharp);
        items.push(MeasuredPhoto { id, key, hash: photo.content_hash.clone(), sig, score });
    }

    let mut assigned = vec![false; items.len()];
    let mut clusters_json = Vec::new();
    let mut all_cluster_members = Vec::new();
    let mut flag_ops = Vec::new();
    let mut dup_total = 0usize;

    for i in 0..items.len() {
        if assigned[i] {
            continue;
        }
        let mut group = vec![(i, 1.0_f32)];
        for j in (i + 1)..items.len() {
            if assigned[j] {
                continue;
            }
            let exact = items[i].key == items[j].key
                || (items[i].hash.is_some() && items[i].hash == items[j].hash);
            let sim = if exact {
                1.0
            } else if let (Some(sa), Some(sb)) = (&items[i].sig, &items[j].sig) {
                lightcraft_pipeline::cull::similarity(sa, sb)
            } else {
                0.0
            };
            if sim >= threshold {
                group.push((j, sim));
            }
        }
        if group.len() >= 2 {
            for &(idx, _) in &group {
                assigned[idx] = true;
            }
            group.sort_by(|&(ia, _), &(ib, _)| items[ib].score.total_cmp(&items[ia].score).then_with(|| items[ia].id.cmp(&items[ib].id)));
            let keeper_idx = group[0].0;
            let keeper_id = items[keeper_idx].id;
            all_cluster_members.push(keeper_id);
            if flag_rejects
                && s.catalog.photo(keeper_id).is_some_and(|ph| ph.flag == Flag::None)
            {
                flag_ops.push(Op::SetFlag { id: keeper_id, flag: Flag::Pick });
            }
            let mut dups = Vec::with_capacity(group.len() - 1);
            let mut min_sim = 1.0_f32;
            for &(idx, sim) in group.iter().skip(1) {
                let did = items[idx].id;
                dups.push(did.0);
                all_cluster_members.push(did);
                min_sim = min_sim.min(sim);
                dup_total += 1;
                if flag_rejects
                    && s.catalog.photo(did).is_some_and(|ph| ph.flag != Flag::Reject)
                {
                    flag_ops.push(Op::SetFlag { id: did, flag: Flag::Reject });
                }
            }
            clusters_json.push(json!({
                "keeper": keeper_id.0,
                "duplicates": dups,
                "similarity": (min_sim * 1000.0).round() / 1000.0,
            }));
        }
    }

    if !flag_ops.is_empty() {
        s.commit("Flag Duplicate Photos", Op::Batch { ops: flag_ops })?;
    }
    if apply_filter {
        s.shelved_filter = None;
        s.filter.only = all_cluster_members;
        s.filter.only_none = s.filter.only.is_empty();
    }

    Ok(json!({
        "clusterCount": clusters_json.len(),
        "duplicateCount": dup_total,
        "clusters": clusters_json,
    }))
}

fn place_bucket_label(photo: &Photo) -> Option<String> {
    let city = photo.meta.city.trim();
    let country = photo.meta.country.trim();
    let loc = photo.meta.location.trim();
    if !city.is_empty() && !country.is_empty() {
        Some(format!("Place: {city}, {country}"))
    } else if !city.is_empty() {
        Some(format!("Place: {city}"))
    } else if !loc.is_empty() {
        Some(format!("Place: {loc}"))
    } else if !country.is_empty() {
        Some(format!("Place: {country}"))
    } else if let Some((lat, lon)) = photo.meta.gps
        && lat.is_finite()
        && lon.is_finite()
    {
        let qlat = (lat * 4.0).round() / 4.0;
        let qlon = (lon * 4.0).round() / 4.0;
        Some(format!("Place: GPS {qlat:.2}, {qlon:.2}"))
    } else {
        None
    }
}

fn date_bucket_label(photo: &Photo) -> Option<String> {
    let raw = photo.captured.as_deref()?.trim();
    if raw.len() >= 10 {
        let ymd = &raw[..10];
        if ymd.as_bytes().get(4) == Some(&b'-') && ymd.as_bytes().get(7) == Some(&b'-') {
            return Some(format!("Event: {ymd}"));
        }
    }
    None
}

fn upsert_album_ops(
    s: &mut Session,
    parent: AlbumId,
    buckets: BTreeMap<String, Vec<PhotoId>>,
    min_photos: usize,
    ops: &mut Vec<Op>,
) -> usize {
    let mut created_or_updated = 0usize;
    for (name, photos) in buckets {
        if photos.len() < min_photos {
            continue;
        }
        if let Some(existing) = s.catalog.albums().find(|a| a.parent == Some(parent) && !a.folder && !a.is_smart() && a.name == name) {
            let mut merged = existing.photos.clone();
            let known: BTreeSet<PhotoId> = merged.iter().copied().collect();
            for pid in photos {
                if !known.contains(&pid) {
                    merged.push(pid);
                }
            }
            if merged != existing.photos {
                ops.push(Op::SetAlbumPhotos { id: existing.id, photos: merged });
                created_or_updated += 1;
            }
        } else {
            let id = s.catalog.alloc_album_id();
            let mut album = Album::new(id, name);
            album.parent = Some(parent);
            album.photos = photos;
            ops.push(Op::AddAlbum { album });
            created_or_updated += 1;
        }
    }
    created_or_updated
}

fn run_auto_organize_albums(s: &mut Session, p: &Value) -> Result<Value> {
    const ROOT_FOLDER: &str = "Movavi Auto-Albums";
    let by_date = p.get("byDate").and_then(Value::as_bool).unwrap_or(true);
    let by_places = p.get("byPlaces").and_then(Value::as_bool).unwrap_or(true);
    let min_photos = p.get("minPhotos").and_then(Value::as_u64).unwrap_or(1).clamp(1, 100) as usize;

    let mut date_buckets: BTreeMap<String, Vec<PhotoId>> = BTreeMap::new();
    let mut place_buckets: BTreeMap<String, Vec<PhotoId>> = BTreeMap::new();

    for photo in s.catalog.photos().filter(|q| q.in_library() && !q.local) {
        if by_date && let Some(lbl) = date_bucket_label(photo) {
            date_buckets.entry(lbl).or_default().push(photo.id);
        }
        if by_places && let Some(lbl) = place_bucket_label(photo) {
            place_buckets.entry(lbl).or_default().push(photo.id);
        }
    }

    let mut ops = Vec::new();
    let folder_id = if let Some(existing) = s.catalog.albums().find(|a| a.folder && a.parent.is_none() && a.name == ROOT_FOLDER) {
        existing.id
    } else {
        let id = s.catalog.alloc_album_id();
        ops.push(Op::AddAlbum { album: Album { folder: true, ..Album::new(id, ROOT_FOLDER) } });
        id
    };

    let date_cnt = upsert_album_ops(s, folder_id, date_buckets, min_photos, &mut ops);
    let place_cnt = upsert_album_ops(s, folder_id, place_buckets, min_photos, &mut ops);
    if !ops.is_empty() {
        s.commit("Movavi Auto-Organize Albums", Op::Batch { ops })?;
    }

    Ok(json!({
        "folderId": folder_id.0,
        "dateAlbums": date_cnt,
        "placeAlbums": place_cnt,
        "totalAlbumsCreated": date_cnt + place_cnt,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::Source;

    #[test]
    fn find_duplicates_and_auto_organize_albums_cluster_and_undo() {
        let mut s = Session::with_demo();
        let all_ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
        assert!(!all_ids.is_empty());

        // Clone first photo as an exact content-hash duplicate with lower rating, and tag GPS/Date
        let first = s.catalog.photo(all_ids[0]).unwrap().as_ref().clone();
        let dup_id = s.catalog.alloc_photo_id();
        let mut dup = first.clone();
        dup.id = dup_id;
        dup.source = Source::File { path: "/tmp/dup_copy.jpg".into() };
        dup.content_hash = Some("sha256_same_movavi_test".into());
        dup.rating = 1;
        dup.captured = Some("2026-08-15T14:20:00".into());
        dup.meta.city = "Seoul".into();
        dup.meta.country = "KR".into();

        let mut orig_meta = first.meta.clone();
        orig_meta.city = "Seoul".into();
        orig_meta.country = "KR".into();
        let mut orig_updated = first;
        orig_updated.content_hash = Some("sha256_same_movavi_test".into());
        orig_updated.rating = 5;
        orig_updated.captured = Some("2026-08-15T14:20:00".into());
        orig_updated.meta = orig_meta;

        s.catalog.apply(Op::RemovePhoto { id: all_ids[0] }).unwrap();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(orig_updated) }).unwrap();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(dup) }).unwrap();

        let res = s
            .execute("movavi.findDuplicates", &json!({ "similarity": 0.95, "flagRejects": true }))
            .expect("movavi.findDuplicates");
        assert!(res["clusterCount"].as_u64().unwrap() >= 1);
        assert!(res["duplicateCount"].as_u64().unwrap() >= 1);
        assert_eq!(s.catalog.photo(dup_id).unwrap().flag, Flag::Reject);
        assert_eq!(s.catalog.photo(all_ids[0]).unwrap().flag, Flag::Pick);

        let org = s
            .execute("movavi.autoOrganizeAlbums", &json!({ "byDate": true, "byPlaces": true }))
            .expect("movavi.autoOrganizeAlbums");
        assert!(org["dateAlbums"].as_u64().unwrap() >= 1);
        assert!(org["placeAlbums"].as_u64().unwrap() >= 1);
        assert!(s.catalog.albums().any(|a| a.name == "Place: Seoul, KR"));
        assert!(s.catalog.albums().any(|a| a.name == "Event: 2026-08-15"));

        // Undo restores pre-album state cleanly
        s.execute("edit.undo", &json!({})).expect("undo autoOrganizeAlbums");
        assert!(!s.catalog.albums().any(|a| a.name == "Place: Seoul, KR"));
    }
}
