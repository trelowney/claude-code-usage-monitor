//! Tests for behaviour only this fork has, kept apart from upstream's tests.
use super::*;
use crate::models::{UsageData, UsageSection};

fn section(percentage: f64) -> UsageSection {
    UsageSection {
        available: true,
        percentage,
        resets_at: None,
    }
}

#[test]
fn classic_names_a_monthly_codex_window_correctly() {
    let theme = ThemeDocument::starter();
    let surface = &theme.surfaces[0];
    let codex = |label: Option<&str>| UsageData {
        weekly: section(3.0),
        weekly_label: label.map(str::to_string),
        ..Default::default()
    };
    let claude = || UsageData {
        session: section(24.0),
        weekly: section(31.0),
        ..Default::default()
    };
    let cases: [(&[ProviderId], Option<&str>, &str); 4] = [
        (&[ProviderId::Codex], None, "weekly-label"),
        (&[ProviderId::Codex], Some("30d"), "codex-monthly-label"),
        (&[ProviderId::Claude, ProviderId::Codex], None, "weekly-label"),
        (
            &[ProviderId::Claude, ProviderId::Codex],
            Some("30d"),
            "opencode-long-label",
        ),
    ];
    for (providers, label, expected) in cases {
        let data = AppUsageData::from_iter(providers.iter().map(|provider| {
            let usage = match provider {
                ProviderId::Codex => codex(label),
                _ => claude(),
            };
            (*provider, usage)
        }));
        let runtime = ThemeRuntime::from_providers(ProviderSet::from_enabled(
            providers.iter().copied(),
        ))
        .with_poll_state(true, false);
        let (width, height) = resolve_surface_size(&theme, 0, Some(&data), runtime);
        let canvas = Canvas {
            width,
            height,
            ..Default::default()
        };
        let (objects, warnings) =
            resolve_objects_for(surface, &canvas, &surface.children, Some(&data), runtime);
        assert!(warnings.is_empty(), "{warnings:?}");
        let shown: Vec<&str> = objects
            .iter()
            .map(|object| object.source.id.as_str())
            .filter(|id| {
                ["weekly-label", "codex-monthly-label", "opencode-long-label"].contains(id)
            })
            .collect();
        assert_eq!(shown, [expected], "{providers:?} {label:?}");
        let y = |id: &str| objects.iter().find(|o| o.source.id == id).unwrap().y;
        assert_eq!(y(expected), y("codex-weekly-segments"), "{providers:?} {label:?}");
        let context = DataContext::from_usage_with_runtime(Some(&data), &canvas, runtime);
        assert_eq!(
            format_template("{codex.weekly.label}", &context),
            label.unwrap_or("7d")
        );
    }
}
