//! History requests by source id (docs/STATE.md P13). The page names the
//! archives it picked stations from; the engine resolves their endpoints,
//! protocols, filters and the fallback order from one snapshot of the
//! configured sources, with [`history_sources`] and [`history_fallbacks`].

use qn_core::{Epoch, Nslc, Station};
use serde::{Deserialize, Serialize};

use crate::history::HistoryFallbackSource;
use crate::sources::{
    DataSourceConfig, HistorySourceOption, HistorySourceQuery, history_fallbacks, history_sources,
};

use super::api::EngineCommand;
use super::history_probe::HistoryFetchTarget;

/// The channels a history fetch asks one archive for, by the id the
/// history picker lists it under (`earthscope-tw-fdsn`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySourceRequest {
    pub source_id: String,
    /// `NET.STA.LOC.CHA`; `NET.STA.*.*` picks a whole station.
    #[serde(default)]
    pub channels: Vec<Nslc>,
}

/// A history fetch resolved from one snapshot of the configured sources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryPlan {
    /// One per request with channels, in the order asked.
    pub targets: Vec<HistoryFetchTarget>,
    /// Every enabled source with FDSN on, in configured order.
    pub fallbacks: Vec<HistoryFallbackSource>,
}

impl HistoryPlan {
    /// The [`EngineCommand::FetchHistory`] that runs this plan over `[t0, t1]`.
    pub fn command(self, t0: Epoch, t1: Epoch, fallback_stations: Vec<Station>) -> EngineCommand {
        EngineCommand::FetchHistory {
            fdsn_url: None,
            protocol: None,
            filter: None,
            t0,
            t1,
            channels: Vec::new(),
            targets: self.targets,
            fallback_sources: self.fallbacks,
            fallback_stations,
        }
    }
}

fn find<'a>(options: &'a [HistorySourceOption], id: &str) -> Option<&'a HistorySourceOption> {
    options.iter().find(|o| o.id == id)
}

/// Resolve `requests` against `sources`: each source id must be one the
/// history picker lists ([`history_sources`]: enabled sources with an
/// archive). Requests without channels are dropped. The fallbacks come from
/// the same list ([`history_fallbacks`]). Refused, with the ids, when a
/// request names a source that is not listed (removed, disabled or with
/// FDSN off), or when no request has channels.
pub fn plan_history_fetch(
    sources: &[DataSourceConfig],
    requests: Vec<HistorySourceRequest>,
) -> Result<HistoryPlan, String> {
    let options = history_sources(sources);
    let mut unknown: Vec<String> = Vec::new();
    let mut targets = Vec::new();
    for request in requests {
        if request.channels.is_empty() {
            continue;
        }
        let Some(option) = find(&options, &request.source_id) else {
            if !unknown.contains(&request.source_id) {
                unknown.push(request.source_id);
            }
            continue;
        };
        targets.push(HistoryFetchTarget {
            id: option.id.clone(),
            name: option.name.clone(),
            protocol: option.protocol,
            endpoint: option.endpoint.clone(),
            filter: option.filter.clone(),
            channels: request.channels,
        });
    }
    if !unknown.is_empty() {
        return Err(format!(
            "not an enabled history source in the settings: {}",
            unknown.join(", ")
        ));
    }
    if targets.is_empty() {
        return Err("no stations selected".into());
    }
    Ok(HistoryPlan {
        targets,
        fallbacks: history_fallbacks(sources),
    })
}

/// The station probe queries for `source_ids`, in the order given. Ids the
/// history picker does not list are skipped; a repeated id is asked once.
pub fn history_queries(
    sources: &[DataSourceConfig],
    source_ids: &[String],
) -> Vec<HistorySourceQuery> {
    let options = history_sources(sources);
    let mut out: Vec<HistorySourceQuery> = Vec::new();
    for id in source_ids {
        if out.iter().any(|q| &q.id == id) {
            continue;
        }
        if let Some(option) = find(&options, id) {
            out.push(HistorySourceQuery {
                id: option.id.clone(),
                protocol: option.protocol,
                endpoint: option.endpoint.clone(),
                filter: option.filter.clone(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{SourceProtocol, earthscope_source, exptech_source};

    fn fdsn(id: &str, url: &str) -> DataSourceConfig {
        DataSourceConfig {
            id: id.into(),
            name: id.to_uppercase(),
            protocol: SourceProtocol::Fdsn,
            endpoint: url.into(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: String::new(),
            use_seedlink: false,
            ..earthscope_source()
        }
    }

    fn request(id: &str, channels: &[&str]) -> HistorySourceRequest {
        HistorySourceRequest {
            source_id: id.into(),
            channels: channels
                .iter()
                .map(|c| Nslc::parse(c).expect("channel"))
                .collect(),
        }
    }

    #[test]
    fn plan_names_each_target_from_the_picker_list() {
        let sources = [earthscope_source(), fdsn("a", "http://a.test")];
        let plan = plan_history_fetch(
            &sources,
            vec![
                request("a", &["TW.YULB.*.*"]),
                request("earthscope-tw", &[]),
                request("earthscope-tw-fdsn", &["TW.NACB..BHZ"]),
            ],
        )
        .expect("plan");
        let got: Vec<(&str, &str, SourceProtocol, &str)> = plan
            .targets
            .iter()
            .map(|t| {
                (
                    t.id.as_str(),
                    t.name.as_str(),
                    t.protocol,
                    t.endpoint.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("a", "A (FDSN)", SourceProtocol::Fdsn, "http://a.test"),
                (
                    "earthscope-tw-fdsn",
                    "EarthScope (FDSN)",
                    SourceProtocol::Fdsn,
                    "https://service.earthscope.org"
                ),
            ]
        );
        assert_eq!(plan.targets[1].filter, earthscope_source().filter);
        assert_eq!(plan.fallbacks, history_fallbacks(&sources));
    }

    #[test]
    fn plan_refuses_unlisted_sources_and_empty_requests() {
        let off = DataSourceConfig {
            enabled: false,
            ..exptech_source()
        };
        let sources = [earthscope_source(), off];
        let err = plan_history_fetch(
            &sources,
            vec![
                request("earthscope-tw-fdsn", &["TW.NACB.*.*"]),
                request("exptech-studio-fdsn", &["TW.SSLB.*.*"]),
                request("gone", &["TW.YULB.*.*"]),
                request("gone", &["TW.HUAL.*.*"]),
            ],
        )
        .expect_err("a disabled and a removed source");
        assert_eq!(
            err,
            "not an enabled history source in the settings: exptech-studio-fdsn, gone"
        );
        let err = plan_history_fetch(&sources, vec![request("earthscope-tw-fdsn", &[])])
            .expect_err("nothing to fetch");
        assert_eq!(err, "no stations selected");
        assert!(plan_history_fetch(&sources, Vec::new()).is_err());
    }

    #[test]
    fn plan_command_carries_the_targets_and_fallbacks() {
        let sources = [fdsn("a", "http://a.test")];
        let plan =
            plan_history_fetch(&sources, vec![request("a", &["TW.YULB.*.*"])]).expect("plan");
        let expected = plan.clone();
        let EngineCommand::FetchHistory {
            fdsn_url,
            protocol,
            filter,
            t0,
            t1,
            channels,
            targets,
            fallback_sources,
            fallback_stations,
        } = plan.command(10.0, 20.0, Vec::new())
        else {
            panic!("a history fetch");
        };
        assert_eq!((fdsn_url, protocol, filter), (None, None, None));
        assert_eq!((t0, t1), (10.0, 20.0));
        assert!(channels.is_empty() && fallback_stations.is_empty());
        assert_eq!(targets, expected.targets);
        assert_eq!(fallback_sources, expected.fallbacks);
    }

    #[test]
    fn queries_follow_the_ids_and_skip_unlisted_ones() {
        let off = DataSourceConfig {
            enabled: false,
            ..fdsn("off", "http://off.test")
        };
        let sources = [earthscope_source(), fdsn("a", "http://a.test"), off];
        let ids: Vec<String> = ["a", "off", "earthscope-tw-fdsn", "a", "gone"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let got = history_queries(&sources, &ids);
        assert_eq!(
            got,
            [
                HistorySourceQuery {
                    id: "a".into(),
                    protocol: SourceProtocol::Fdsn,
                    endpoint: "http://a.test".into(),
                    filter: String::new(),
                },
                HistorySourceQuery {
                    id: "earthscope-tw-fdsn".into(),
                    protocol: SourceProtocol::Fdsn,
                    endpoint: "https://service.earthscope.org".into(),
                    filter: earthscope_source().filter,
                },
            ]
        );
        assert!(history_queries(&sources, &[]).is_empty());
    }
}
