//! Temporary check for the 2.27.1 port (removed before merging to main):
//! the regenerated Classic must draw exactly what v2.27.0-trelowney.1's drew
//! for every provider that existed then, including the red (>=80%) segments,
//! in both appearances and both usage directions.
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
    let before = load(include_str!("classic-before-port.json"));
    let after = ThemeDocument::starter();

    let all_but_openrouter: Vec<ProviderId> = ProviderId::ALL
        .into_iter()
        .filter(|provider| *provider != ProviderId::OpenRouter)
        .collect();
    let provider_sets: [&[ProviderId]; 4] = [
        &[ProviderId::Claude],
        &[ProviderId::Claude, ProviderId::Codex],
        &[ProviderId::Codex, ProviderId::Antigravity, ProviderId::Copilot],
        &all_but_openrouter,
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

#[test]
fn openrouter_turns_red_from_eighty_percent_in_classic() {
    let theme = ThemeDocument::starter();
    let runtime =
        ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::OpenRouter]))
            .with_poll_state(true, false);
    for (weekly, red) in [(79.0, false), (80.0, true), (95.0, true)] {
        let data = usage_for(&[ProviderId::OpenRouter], 0.0, weekly);
        for countdown in [false, true] {
            for dark in [true, false] {
                let drawn = crate::theme::with_dark_mode(dark, || {
                    render_theme_surface_with_runtime(
                        &theme,
                        0,
                        Some(&data),
                        runtime.with_countdown(countdown),
                    )
                });
                let label = format!("weekly={weekly} countdown={countdown} dark={dark}");
                assert!(drawn.warnings.is_empty(), "{:?}", drawn.warnings);
                // At 95% used, the countdown gauge has only a sliver left.
                if weekly < 95.0 || !countdown {
                    assert_eq!(
                        drawn.pixels.iter().any(|pixel| *pixel == 0xFFDC2626),
                        red,
                        "{label}"
                    );
                }
            }
        }
    }
}
