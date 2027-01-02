//! EDID belongs to a physical input, independently of the active target or stream.
use super::inventory::VideoInputStatusQuery;
use crate::{
    config::EdidProfile,
    error::{AppError, Result},
    runtime::try_apply_lock,
    state::AppState,
    video::{edid, ms21xx},
};
use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

type Presets = BTreeMap<String, String>;

fn bad(reason: impl ToString) -> AppError {
    AppError::BadRequest(reason.to_string())
}

fn failure(reason: impl ToString) -> AppError {
    AppError::VideoError(reason.to_string())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    Add { name: String, hex: String },
    Rename { name: String, new_name: String },
    Delete { name: String },
}

fn edit(presets: &mut Presets, action: Edit) -> Result<()> {
    let check = |s: &str| {
        if s.trim().is_empty()
            || s.trim() != s
            || s.chars().count() > 64
            || s.chars().any(char::is_control)
            || presets.contains_key(s)
            || matches!(s, "__proto__" | "constructor" | "prototype")
        {
            return Err(bad("EDID preset name invalid or already used"));
        }
        Ok(())
    };
    match action {
        Edit::Add { name, hex } => {
            check(&name)?;
            let value = edid::normalize(&hex).map_err(bad)?;
            if value.is_empty() || presets.len() >= 64 {
                return Err(bad("Expected EDID data and at most 64 presets"));
            }
            presets.insert(name, value);
        }
        Edit::Rename { name, new_name } => {
            check(&new_name)?;
            let value = presets
                .remove(&name)
                .ok_or_else(|| bad("Preset not found"))?;
            presets.insert(new_name, value);
        }
        Edit::Delete { name } => {
            presets
                .remove(&name)
                .ok_or_else(|| bad("Preset not found"))?;
        }
    }
    Ok(())
}

pub(crate) async fn edit_preset(
    State(state): State<Arc<AppState>>,
    Json(action): Json<Edit>,
) -> Result<Json<Presets>> {
    let _guard = try_apply_lock(&state.config_apply_locks.video, "video")?;
    let mut presets = state.config.get().edid_presets.clone();
    edit(&mut presets, action)?;
    state
        .config
        .update(|config| config.edid_presets = presets.clone())
        .await?;
    Ok(Json(presets))
}

#[derive(Clone)]
struct Input {
    path: PathBuf,
    key: String,
    // Only USB devices have a connection session. For RK the key is the bridge kind.
    session: String,
}

impl Input {
    async fn find(state: &AppState, path: &str) -> Result<Self> {
        let d = state
            .stream_manager
            .list_devices()
            .await?
            .into_iter()
            .find(|d| d.path == std::path::Path::new(path))
            .ok_or_else(|| bad("Capture device unavailable"))?;
        tokio::task::spawn_blocking(move || {
            let path = d.path;
            let (key, session) = if d.driver == "uvcvideo" {
                ms21xx::edid_device(&path).ok_or_else(|| bad("Unsupported USB capture card"))?
            } else {
                let kind = d
                    .bridge_kind
                    .ok_or_else(|| bad("Unsupported EDID device"))?;
                (kind, String::new())
            };
            Ok(Self { path, key, session })
        })
        .await
        .map_err(failure)?
    }

    fn is_usb(&self) -> bool {
        !self.session.is_empty()
    }

    fn read(&self) -> Result<String> {
        if self.is_usb() {
            let bytes =
                ms21xx::edid(&self.path, &self.key, &self.session, None).map_err(failure)?;
            return Ok(edid::encode_hex(&bytes));
        }
        let raw = edid::current_for_device(&self.path, Some(&self.key))
            .ok_or_else(|| failure("Failed to read EDID"))?;
        let hex = edid::normalize(&raw).map_err(failure)?;
        if hex.is_empty() {
            return Err(failure("Empty EDID"));
        }
        Ok(hex)
    }

    fn write(&self, expected: &str, next: &str) -> Result<String> {
        if self.is_usb() {
            let old = edid::decode_hex(expected).map_err(bad)?;
            let data = edid::decode_hex(next).map_err(bad)?;
            ms21xx::edid(&self.path, &self.key, &self.session, Some((&old, &data)))
                .map_err(failure)?;
            return Ok(next.to_owned());
        }
        if self.read()? != expected {
            return Err(bad("EDID changed. Refresh before applying."));
        }
        let apply =
            |value| edid::apply_for_device(&self.path, Some(&self.key), value).map_err(failure);
        apply(next)?;
        match self.read() {
            Ok(value) if next.is_empty() || value == next => Ok(value),
            _ => {
                apply(expected)?;
                Err(failure("EDID readback failed. Previous EDID requested."))
            }
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Details {
    key: String,
    session: String,
    current: String,
    original: String,
    presets: Presets,
}

fn original(profile: Option<&EdidProfile>, session: &str, current: &str) -> String {
    profile
        .filter(|p| p.session == session)
        .map(|p| p.original.clone())
        .unwrap_or_else(|| current.to_owned())
}

pub(crate) async fn get(
    State(state): State<Arc<AppState>>,
    Query(query): Query<VideoInputStatusQuery>,
) -> Result<Json<Details>> {
    let _guard = state.config_apply_locks.video.lock().await;
    let input = Input::find(&state, &query.device).await?;
    let reader = input.clone();
    let current = tokio::task::spawn_blocking(move || reader.read())
        .await
        .map_err(failure)??;
    let config = state.config.get();
    Ok(Json(Details {
        original: original(
            config.edid_profiles.get(&input.key),
            &input.session,
            &current,
        ),
        current,
        key: input.key,
        session: input.session,
        presets: config.edid_presets.clone(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    device: String,
    key: String,
    session: String,
    expected: String,
    hex: String,
}

pub(crate) async fn apply(
    State(state): State<Arc<AppState>>,
    Json(req): Json<Change>,
) -> Result<Json<String>> {
    let selected = edid::normalize(&req.hex).map_err(bad)?;
    let expected = edid::normalize(&req.expected).map_err(bad)?;
    if expected.is_empty() {
        return Err(bad("Missing current EDID"));
    }
    let guard = try_apply_lock(&state.config_apply_locks.video, "video")?;
    let input = Input::find(&state, &req.device).await?;
    if req.key != input.key || req.session != input.session {
        return Err(bad("Capture device changed"));
    }
    // Complete hardware write and database update even on HTTP disconnect.
    tokio::spawn(async move {
        let _guard = guard;
        let config = state.config.get();
        let original = original(
            config.edid_profiles.get(&input.key),
            &input.session,
            &expected,
        );
        let next = if input.is_usb() && selected.is_empty() {
            original.clone()
        } else {
            selected.clone()
        };
        let writer = input.clone();
        let old = expected.clone();
        let current = tokio::task::spawn_blocking(move || writer.write(&old, &next))
            .await
            .map_err(failure)??;
        let profile = EdidProfile {
            session: input.session.clone(),
            original,
            selected,
        };
        if let Err(err) = state
            .config
            .update(|config| {
                config.edid_profiles.insert(input.key.clone(), profile);
            })
            .await
        {
            tokio::task::spawn_blocking(move || input.write(&current, &expected))
                .await
                .map_err(failure)??;
            return Err(err);
        }
        Ok(Json(current))
    })
    .await
    .map_err(failure)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usb_defaults_do_not_follow_a_replacement_card() {
        let p = EdidProfile {
            session: "boot:4".into(),
            original: "before".into(),
            selected: "after".into(),
        };
        assert_eq!(original(Some(&p), "boot:4", "after"), "before");
        assert_eq!(original(Some(&p), "boot:5", "replacement"), "replacement");
    }
    #[test]
    fn library_never_overwrites_an_existing_preset() {
        let mut p = Presets::from([("a".into(), "one".into()), ("b".into(), "two".into())]);
        assert!(edit(
            &mut p,
            Edit::Rename {
                name: "a".into(),
                new_name: "b".into()
            }
        )
        .is_err());
        assert_eq!(p["a"], "one");
        assert!(edit(
            &mut p,
            Edit::Add {
                name: "x".into(),
                hex: "".into()
            }
        )
        .is_err());
        edit(
            &mut p,
            Edit::Rename {
                name: "b".into(),
                new_name: "c".into(),
            },
        )
        .unwrap();
        edit(&mut p, Edit::Delete { name: "a".into() }).unwrap();
        assert_eq!(p, Presets::from([("c".into(), "two".into())]));
    }
}
