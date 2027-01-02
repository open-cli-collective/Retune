//! Stateless transitions for hosts retaining independent windows and playback
//! origins. Search rows and other UI state never cross this boundary.
use super::SpotifyHistory;
use crate::services::SpotifyNavigation;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SpotifyRouteAction {
    Open { entry: SpotifyNavigation },
    Back,
    Restore { uri: String },
}

#[derive(Deserialize, JsonSchema)]
pub struct SpotifyRouteRequest {
    pub query: String,
    pub navigation: Vec<SpotifyNavigation>,
    pub action: SpotifyRouteAction,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SpotifyBackTarget {
    Library,
    Results,
    Artist,
    Album,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyRoute {
    pub navigation: Vec<SpotifyNavigation>,
    pub back_to: SpotifyBackTarget,
    pub close: bool,
    pub reveal: Option<String>,
}

impl SpotifyRouteRequest {
    pub fn resolve(self) -> SpotifyRoute {
        let direct = self.query.trim().is_empty();
        let mut history = SpotifyHistory::from_pages(self.navigation);
        let mut reveal = None;
        match self.action {
            SpotifyRouteAction::Open { entry } => history.open(entry),
            SpotifyRouteAction::Back => {
                history.back();
            }
            SpotifyRouteAction::Restore { uri } => match history.pages_mut().last_mut() {
                Some(SpotifyNavigation::Album { highlight, .. }) => *highlight = uri,
                None if !direct => reveal = Some(uri),
                _ => {}
            },
        }
        let navigation = history.into_pages();
        let back_to = match navigation.iter().rev().nth(1) {
            Some(SpotifyNavigation::Album { .. }) => SpotifyBackTarget::Album,
            Some(SpotifyNavigation::Artist { .. }) => SpotifyBackTarget::Artist,
            None if direct => SpotifyBackTarget::Library,
            None => SpotifyBackTarget::Results,
        };
        SpotifyRoute {
            close: direct && navigation.is_empty(),
            navigation,
            back_to,
            reveal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn route(query: &str, navigation: Value, action: Value) -> Value {
        let request: SpotifyRouteRequest = serde_json::from_value(
            json!({ "query":query, "navigation":navigation,"action":action }),
        )
        .unwrap();
        serde_json::to_value(request.resolve()).unwrap()
    }

    #[test]
    fn restoring_an_album_only_retargets_the_current_occurrence() {
        let original = json!({"kind":"album","uri":"a","highlight":"original"});
        let artist = json!({"kind":"artist","id":"x"});
        let path = json!([original,artist,{"kind":"album","uri":"a"}]);
        let restored = route("", path, json!({"kind":"restore","uri":"playing"}));
        assert_eq!(restored["navigation"][0], original);
        assert_eq!(restored["navigation"][2]["highlight"], "playing");
        assert_eq!(restored["backTo"], "artist");
        let back = |state: Value| route("", state["navigation"].clone(), json!({"kind":"back"}));
        let middle = back(restored);
        assert_eq!(middle["backTo"], "album");
        let root = back(middle);
        assert_eq!(root["backTo"], "library");
        assert_eq!(root["navigation"], json!([original]));
        assert_eq!(back(root)["close"], true);
    }

    #[test]
    fn returning_to_search_preserves_results_and_consumes_the_reveal() {
        let restored = route("jazz", json!([]), json!({"kind":"restore","uri":"playing"}));
        assert_eq!(restored["reveal"], "playing");
        let open = route(
            "jazz",
            json!([]),
            json!({"kind":"open","entry":{"kind":"album","uri":"a"}}),
        );
        assert_eq!(open["backTo"], "results");
        assert_eq!(open["navigation"][0], json!({"kind":"album","uri":"a"}));
        let root = route("jazz", open["navigation"].clone(), json!({"kind":"back"}));
        assert_eq!(root["close"], false);
        assert!(root["reveal"].is_null());
    }
}
