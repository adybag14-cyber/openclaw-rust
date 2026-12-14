//! Device-local avatar policy. Accept only bounded noninterlaced PNGs
//! with no metadata chunks. No URL, path, SVG, executable, network
//! resource or external decoder participates in an avatar change.
use super::{digest, invalid, only, Checked, Value};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use miniz_oxide::inflate::{
    core::{decompress, inflate_flags, DecompressorOxide},
    TINFLStatus,
};
use serde::{Deserialize, Serialize};

pub(super) const MIME: &str = "image/png";
const LIMIT_BYTES: usize = 512 * 1024;
const MAX_SIDE: usize = 512;
const MAX_STEPS: usize = 256;
const MAGIC: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Avatar {
    data: String,
    revision: String,
}

fn number(four: &[u8]) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(four.try_into().ok()?)).ok()
}

fn checksum(bytes: &[u8]) -> [u8; 4] {
    let mut hash = u32::MAX;
    for &byte in bytes {
        hash ^= u32::from(byte);
        for _ in 0..8 {
            hash = if hash & 1 == 1 {
                (hash >> 1) ^ 0xedb8_8320
            } else {
                hash >> 1
            };
        }
    }
    (!hash).to_be_bytes()
}

fn chunk<'a>(remaining: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let input = *remaining;
    let length = number(input.get(..4)?)?;
    let end = 8usize.checked_add(length)?;
    let total = end.checked_add(4)?;
    if input.get(end..total)? != checksum(input.get(4..end)?) {
        return None;
    }
    *remaining = input.get(total..)?;
    Some((input.get(4..8)?, input.get(8..end)?))
}

fn validate(bytes: &[u8]) -> Option<()> {
    if bytes.len() > LIMIT_BYTES {
        return None;
    }
    let mut data = bytes.strip_prefix(&MAGIC)?;
    let (kind, header) = chunk(&mut data)?;
    if kind != b"IHDR" || header.len() != 13 || header[8] != 8 || header[10..] != [0, 0, 0] {
        return None;
    }
    let width = number(&header[..4])?;
    let height = number(&header[4..8])?;
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let channels = match header[9] {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let row = width * channels + 1;
    let mut compressed = Vec::new();
    let mut ended = false;
    for _ in 0..MAX_STEPS {
        let (kind, payload) = chunk(&mut data)?;
        if kind == b"IDAT" && !payload.is_empty() {
            compressed.extend_from_slice(payload);
        } else if kind == b"IEND" && payload.is_empty() && data.is_empty() {
            ended = true;
            break;
        } else {
            return None;
        }
    }
    if !ended || compressed.is_empty() {
        return None;
    }
    // Allocate by the bounded IHDR layout, not a decompressor estimate.
    let expected = row * height;
    let mut scanlines = vec![0; expected + 1];
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
        | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut state = Box::new(DecompressorOxide::default());
    let (status, read, written) = decompress(&mut state, &compressed, &mut scanlines, 0, flags);
    if status != TINFLStatus::Done
        || read != compressed.len()
        || written != expected
        || !scanlines[..expected]
            .chunks_exact(row)
            .all(|line| line[0] <= 4)
    {
        return None;
    }
    Some(())
}

impl Avatar {
    fn inspect(text: &str) -> Option<String> {
        if text.is_empty() || text.len() > 700_000 {
            return None;
        }
        let bytes = STANDARD.decode(text).ok()?;
        validate(&bytes)?;
        Some(format!("{}-png", digest(&bytes)))
    }

    fn parse(p: &Value) -> Checked<Self> {
        only(p, &["profileId", "mime", "avatarBase64"])?;
        let _id = p["profileId"]
            .as_str()
            .filter(|s| super::hex(s))
            .ok_or_else(invalid)?;
        let raw = p["avatarBase64"]
            .as_str()
            .filter(|s| s.len() <= 700_000)
            .ok_or_else(invalid)?;
        if p["mime"].as_str() != Some(MIME) {
            return Err(invalid());
        }
        let data = raw.trim();
        let revision = Self::inspect(data).ok_or_else(invalid)?;
        Ok(Self {
            data: data.to_owned(),
            revision,
        })
    }

    pub(super) fn revision(&self) -> &str {
        &self.revision
    }

    pub(super) fn valid(&self) -> bool {
        if self.data.len() > 700_000 {
            return false;
        }
        let Ok(raw) = STANDARD.decode(&self.data) else {
            return false;
        };
        raw.len() <= LIMIT_BYTES
            && raw.starts_with(&MAGIC)
            && self.revision == format!("{}-png", digest(&raw))
    }

    pub(super) fn valid_payload(&self) -> bool {
        Self::inspect(&self.data).as_deref() == Some(self.revision.as_str())
    }
}

impl super::Store {
    /// Signatures and policy are checked before entering this path. Only
    /// the caller's existing device-local profile can receive new bytes.
    pub(crate) async fn update_avatar<G: Send + 'static>(
        &self,
        params: &Value,
        actor: &super::Principal,
        authority: impl FnOnce() -> Option<G> + Send + 'static,
    ) -> super::RpcDispatchOutcome {
        // Bound the copy before the worker owns it. The blocking step also
        // verifies the format and checksums before any change can be stored.
        if !super::hex(&actor.verified_key_id)
            || only(params, &["profileId", "mime", "avatarBase64"]).is_err()
            || params["mime"].as_str() != Some(MIME)
            || !params["avatarBase64"]
                .as_str()
                .is_some_and(|text| !text.is_empty() && text.len() <= 700_000)
        {
            return invalid();
        }
        let mut current = self.state.clone().lock_owned().await;
        let id = current.identity(actor);
        if params.get("profileId").and_then(|v| v.as_str()) != Some(id.as_str())
            || !current.profiles.contains_key(&id)
        {
            return invalid();
        }
        let input = params.clone();
        let online = self.online.clone();
        let path = self.path.clone();
        let result = tokio::task::spawn_blocking(move || -> Checked<Value> {
            let avatar = Avatar::parse(&input)?;
            let mut next = current.clone();
            let profile = next.profiles.get_mut(&id).ok_or_else(invalid)?;
            let revision = avatar.revision().to_owned();
            if profile.avatar.as_ref() != Some(&avatar) {
                profile.avatar = Some(avatar);
                profile.updated_at = super::now_ms().max(profile.updated_at);
            }
            let response =
                serde_json::json!({"profile":profile.public(&id),"avatarRevision":revision});
            // Check the socket and current configuration immediately before
            // commit. A failed, changed or stale peer cannot publish a revision.
            if !next.valid() {
                return Err(invalid());
            }
            let _live = authority().ok_or_else(super::unavailable)?;
            if *current == next {
                if super::Disk::load(&path)?.as_ref() != Some(&*current) {
                    return Err(super::unavailable());
                }
            } else {
                Self::commit(&mut current, next, &id, &path, &online)?;
            }
            Ok(response)
        })
        .await;
        match result {
            Ok(Ok(v)) => super::RpcDispatchOutcome::Handled(v),
            Ok(Err(e)) => e,
            Err(_) => super::unavailable(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec_zlib;

    fn append(bytes: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
        bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = bytes.len();
        bytes.extend_from_slice(tag);
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(&checksum(&bytes[start..]));
    }
    fn fixture(width: u32, channel: u8, pixels: &[u8], padding: &[u8]) -> Vec<u8> {
        let mut image = MAGIC.to_vec();
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&[0, 0, 0, 1, 8, channel, 0, 0, 0]);
        append(&mut image, b"IHDR", &header);
        let mut pixels = compress_to_vec_zlib(pixels, 5);
        pixels.extend_from_slice(padding);
        let split = pixels.len() / 2;
        append(&mut image, b"IDAT", &pixels[..split]);
        append(&mut image, b"IDAT", &pixels[split..]);
        append(&mut image, b"IEND", &[]);
        image
    }

    #[test]
    fn validates_layout_crc_frame_and_exact_inflated_extent() {
        let valid = fixture(1, 6, &[0, 56, 96, 192, 255], &[]);
        assert!(validate(&valid).is_some());
        for cut in 0..valid.len() {
            assert!(validate(&valid[..cut]).is_none());
        }
        for i in 0..valid.len() {
            let mut v = valid.clone();
            v[i] ^= 1;
            assert!(validate(&v).is_none());
        }
        for (color, n) in [(0, 1), (2, 3), (4, 2), (6, 4)] {
            let mut pixels = vec![12; MAX_SIDE * n + 1];
            for filter in 0..=4 {
                pixels[0] = filter;
                assert!(validate(&fixture(MAX_SIDE as u32, color, &pixels, &[])).is_some());
            }
        }
        let mut trailing = valid.clone();
        trailing.push(0);
        let mut text = valid[..valid.len() - 12].to_vec();
        append(&mut text, b"tEXt", b"not stored");
        append(&mut text, b"IEND", &[]);
        for file in [
            trailing,
            text,
            fixture(0, 0, &[0, 1], &[]),
            fixture(MAX_SIDE as u32 + 1, 0, &vec![0; MAX_SIDE + 2], &[]),
            fixture(1, 3, &[0, 1], &[]),
            fixture(1, 0, &[5, 1], &[]),
            fixture(1, 0, &[0], &[]),
            fixture(1, 0, &[0, 1, 2], &[]),
            fixture(1, 0, &[0, 1], &[1, 2, 3]),
            fixture(1, 0, &vec![0; 64 * 1024], &[]),
        ] {
            assert!(validate(&file).is_none());
        }
    }
}
