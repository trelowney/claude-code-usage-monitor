//! Temporary check for the 2.27.0 port (removed before merging to main):
//! the fork's Classic regenerated from upstream's single-layer light-mode
//! colours must draw exactly what the previous fork Classic (separate dark
//! and light layers, from v2.23.0-trelowney.1) drew, including the red
//! (>=80%) segments, in both appearances and both usage directions.
use super::*;
use crate::models::{CreditsSection, UsageData, UsageLimit, UsageSection};

fn section(percentage: f64) -> UsageSection {
    UsageSection {
        available: true,
        percentage,
        resets_at: None,
    }
}

fn usage_for(providers: &[ProviderId], session: f64, weekly: f64) -> AppUsageData {
    AppUsageData::from_iter(providers.iter().map(|provider| {
        let mut data = UsageData {
            session: section(session),
            weekly: section(weekly),
            ..Default::default()
        };
        if *provider == ProviderId::Claude {
            data.limits = vec![UsageLimit {
                key: "weekly_scoped_fable".into(),
                kind: "weekly_scoped".into(),
                label: "Fable".into(),
                model: Some("Fable".into()),
                is_active: true,
                usage: section(weekly),
                ..Default::default()
            }];
        }
        if matches!(provider, ProviderId::Claude | ProviderId::Codex) && weekly >= 100.0 {
            data.credits = Some(CreditsSection {
                percentage: session,
                remaining: 10.0,
                total: 50.0,
            });
        }
        (*provider, data)
    }))
}

#[test]
fn regenerated_classic_draws_exactly_what_the_previous_fork_classic_drew() {
    let load = |source: &str| {
        let mut theme: ThemeDocument = serde_json::from_str(source).unwrap();
        theme.prepare_runtime();
        assert!(theme.validate().is_empty(), "{:?}", theme.validate());
        theme
    };
    let before = load(include_str!("classic-before-light-colours.json"));
    let after = ThemeDocument::starter();

    let all_but_mistral: Vec<ProviderId> = ProviderId::ALL
        .into_iter()
        .filter(|provider| *provider != ProviderId::Mistral)
        .collect();
    let provider_sets: [&[ProviderId]; 4] = [
        &[ProviderId::Claude],
        &[ProviderId::Claude, ProviderId::Codex],
        &[ProviderId::Codex, ProviderId::Antigravity, ProviderId::Copilot],
        &all_but_mistral,
    ];
    let mut compared = 0;
    let mut red_seen = false;
    for providers in provider_sets {
        let runtime = ThemeRuntime::from_providers(ProviderSet::from_enabled(
            providers.iter().copied(),
        ))
        .with_poll_state(true, false);
        for (session, weekly) in [
            (0.0, 0.0),
            (37.0, 12.0),
            (79.9, 79.0),
            (80.0, 81.0),
            (95.0, 64.0),
            (100.0, 100.0),
        ] {
            let data = usage_for(providers, session, weekly);
            for countdown in [false, true] {
                let runtime = runtime.with_countdown(countdown);
                for dark in [true, false] {
                    let render = |theme: &ThemeDocument| {
                        crate::theme::with_dark_mode(dark, || {
                            render_theme_surface_with_runtime(theme, 0, Some(&data), runtime)
                        })
                    };
                    let (old, new) = (render(&before), render(&after));
                    assert!(new.warnings.is_empty(), "{:?}", new.warnings);
                    let label = format!(
                        "providers={providers:?} session={session} weekly={weekly} \
                         countdown={countdown} dark={dark}"
                    );
                    assert_eq!((old.width, old.height), (new.width, new.height), "{label}");
                    let differing = old
                        .pixels
                        .iter()
                        .zip(&new.pixels)
                        .filter(|(a, b)| a != b)
                        .count();
                    assert_eq!(differing, 0, "{differing} pixels differ: {label}");
                    red_seen |= new
                        .pixels
                        .iter()
                        .any(|pixel| *pixel == 0xFFDC2626);
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 4 * 6 * 2 * 2);
    assert!(red_seen, "the >=80% segments must draw red");
}
