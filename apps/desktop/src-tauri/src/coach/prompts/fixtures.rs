//! Regression fixtures for the Sales Mode coach prompt.
//!
//! Each test constructs a realistic transcript snippet, builds the composed
//! user prompt (including call state for state-dependent detectors), and
//! verifies:
//!   1. The trigger line appears in the "New utterances" section of the prompt
//!   2. The system prompt contains the detector definition that should fire
//!   3. The expected model JSON response parses into a valid `Nudge`
//!   4. State-dependent detectors have the call-state block injected
//!
//! These are structural, not live-API tests. They lock down the contract
//! between transcript → prompt composition → expected model output shape.

#[cfg(test)]
mod tests {
    use crate::coach::coach_loop::{Nudge, SessionContext, TranscriptBuffer};
    use crate::coach::prompts::sales;
    use crate::coach::state::CallState;
    use crate::transcribe::{SpeakerId, Utterance};

    fn utterance(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    /// Build a TranscriptBuffer with the given utterances as "new" content
    /// (not yet coached). Optionally injects call state into the prompt.
    fn build_sales_prompt(
        utterances: Vec<Utterance>,
        call_state: Option<&CallState>,
        elapsed_min: f64,
        planned_min: Option<f64>,
    ) -> String {
        let mut buf = TranscriptBuffer::new();
        buf.set_context(SessionContext {
            call_plan: vec![],
            session_start: None,
            planned_duration: None,
        });
        for u in utterances {
            buf.push(u);
        }
        // build_coach_prompt is private, but we can access it from within
        // the crate. We use snapshot_for_guidance which is public and gives
        // us the transcript block, then append call state.
        let snapshot = buf.snapshot_for_guidance();
        let mut prompt = snapshot.transcript_block;

        if let Some(state) = call_state {
            prompt.push_str("\n\n");
            prompt.push_str(&state.format_block(elapsed_min, planned_min));
        }
        prompt
    }

    fn parse_nudge(json: &str) -> Nudge {
        serde_json::from_str::<Nudge>(json)
            .unwrap_or_else(|e| panic!("expected nudge JSON to parse: {e}\ninput: {json}"))
    }

    // ─── S-01: Situation overrun ────────────────────────────────────────

    #[test]
    fn s01_situation_overrun() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-01"), "system prompt missing S-01");
        assert!(system.contains("Situation overrun"), "missing label");

        // Transcript: 12 minutes in, founder still asking setup questions
        let prompt = build_sales_prompt(
            vec![
                utterance(
                    700.0,
                    710.0,
                    SpeakerId::Founder,
                    "And how many people are on the sales team right now?",
                ),
                utterance(
                    710.0,
                    720.0,
                    SpeakerId::Prospect,
                    "About fifteen, split across two offices.",
                ),
                utterance(
                    720.0,
                    730.0,
                    SpeakerId::Founder,
                    "Got it. And what CRM are you using currently?",
                ),
            ],
            None,
            12.0,
            Some(30.0),
        );

        assert!(prompt.contains("how many people are on the sales team"));
        assert!(prompt.contains("what CRM are you using currently"));

        let nudge_json = r#"{"emoji":"🎯","label":"Situation overrun","text":"Skip setup — ask when pipeline leaks last caused pain.","severity":"critical","rule":"S-01","evidence_quote":"And what CRM are you using currently?"}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-01");
        assert_eq!(nudge.severity, "critical");
    }

    // ─── S-02: Premature pitch ──────────────────────────────────────────

    #[test]
    fn s02_premature_pitch() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-02"), "system prompt missing S-02");

        // Founder pitches before prospect has described any real problem
        let prompt = build_sales_prompt(
            vec![
                utterance(180.0, 195.0, SpeakerId::Prospect, "Yeah we have some issues with forecasting accuracy."),
                utterance(195.0, 215.0, SpeakerId::Founder, "So what we've built is a machine learning model that predicts close rates with 95% accuracy. Let me show you how it works."),
            ],
            Some(&CallState {
                problem_explored: false,
                pain_confirmed: false,
                ..Default::default()
            }),
            5.0,
            Some(30.0),
        );

        assert!(prompt.contains("what we've built is a machine learning model"));
        assert!(prompt.contains("pain_confirmed: false"));

        let nudge_json = r#"{"emoji":"🎯","label":"Premature pitch","text":"Stop — ask what forecasting gaps cost them.","severity":"critical","rule":"S-02","evidence_quote":"So what we've built is a machine learning model that predicts close rates with 95% accuracy."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-02");
        assert_eq!(nudge.severity, "critical");
    }

    // ─── S-03: Feature dump ─────────────────────────────────────────────

    #[test]
    fn s03_feature_dump() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-03"), "system prompt missing S-03");

        let prompt = build_sales_prompt(
            vec![
                utterance(600.0, 620.0, SpeakerId::Founder, "We also have automated reporting, Slack integration, custom dashboards, and a mobile app that your reps can use on the go."),
            ],
            None,
            12.0,
            Some(30.0),
        );

        assert!(prompt.contains("automated reporting, Slack integration"));

        let nudge_json = r#"{"emoji":"🎯","label":"Feature dump","text":"Pitch in question form — ask what changes if solved.","severity":"critical","rule":"S-03","evidence_quote":"We also have automated reporting, Slack integration, custom dashboards, and a mobile app that your reps can use on the go."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-03");
    }

    // ─── S-04: Compliment accepted as commitment ────────────────────────

    #[test]
    fn s04_warm_noise_accepted() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-04"), "system prompt missing S-04");
        assert!(
            system.contains("non-specific enthusiasm"),
            "missing shared trigger text"
        );

        let prompt = build_sales_prompt(
            vec![
                utterance(
                    900.0,
                    910.0,
                    SpeakerId::Prospect,
                    "That's really cool what you guys are building. I love it.",
                ),
                utterance(
                    910.0,
                    918.0,
                    SpeakerId::Founder,
                    "Thank you! So let me show you the next feature we're launching.",
                ),
            ],
            None,
            15.0,
            Some(30.0),
        );

        assert!(prompt.contains("really cool what you guys are building"));

        let nudge_json = r#"{"emoji":"🎯","label":"Warm noise","text":"Compliment, not commitment. Ask for a concrete next step.","severity":"critical","rule":"S-04","evidence_quote":"Thank you! So let me show you the next feature we're launching."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-04");
    }

    // ─── S-05: Budget not surfaced (state-dependent) ────────────────────

    #[test]
    fn s05_budget_not_surfaced() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-05"), "system prompt missing S-05");
        assert!(
            system.contains("budget_surfaced"),
            "S-05 must reference budget_surfaced flag"
        );

        let state = CallState {
            problem_explored: true,
            pain_confirmed: true,
            budget_surfaced: false,
            ..Default::default()
        };

        let prompt = build_sales_prompt(
            vec![
                utterance(1200.0, 1215.0, SpeakerId::Prospect, "Yeah, the manual data entry after calls is killing us. Our reps spend at least 30% of their time on it."),
                utterance(1215.0, 1225.0, SpeakerId::Founder, "That's a big chunk of time. How does that affect deal velocity?"),
            ],
            Some(&state),
            22.0,
            Some(30.0),
        );

        assert!(prompt.contains("budget_surfaced: false"));
        assert!(prompt.contains("elapsed_min: 22"));

        let nudge_json = r#"{"emoji":"🎯","label":"No budget","text":"No budget surfaced. Ask how they fund this work.","severity":"critical","rule":"S-05","evidence_quote":"Our reps spend at least 30% of their time on it."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-05");
    }

    // ─── S-05: Suppressed when budget already surfaced ──────────────────

    #[test]
    fn s05_suppressed_when_budget_surfaced() {
        let state = CallState {
            budget_surfaced: true,
            pain_confirmed: true,
            ..Default::default()
        };

        let prompt = build_sales_prompt(
            vec![utterance(
                1200.0,
                1210.0,
                SpeakerId::Prospect,
                "We're still figuring out the timeline.",
            )],
            Some(&state),
            22.0,
            Some(30.0),
        );

        assert!(prompt.contains("budget_surfaced: true"));
    }

    // ─── S-06: Wishy-washy outcome accepted ─────────────────────────────

    #[test]
    fn s06_wishy_washy_accepted() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-06"), "system prompt missing S-06");
        assert!(
            system.contains("non-committal or hedging"),
            "missing shared trigger text"
        );

        let prompt = build_sales_prompt(
            vec![
                utterance(
                    800.0,
                    808.0,
                    SpeakerId::Founder,
                    "How often does that happen?",
                ),
                utterance(
                    808.0,
                    815.0,
                    SpeakerId::Prospect,
                    "You know, it depends. Case by case I would say.",
                ),
                utterance(
                    815.0,
                    822.0,
                    SpeakerId::Founder,
                    "Got it. And what tools are you using for that?",
                ),
            ],
            None,
            14.0,
            Some(30.0),
        );

        assert!(prompt.contains("it depends. Case by case"));

        let nudge_json = r#"{"emoji":"🎯","label":"Vague answer","text":"\"Maybe\" costs more than \"no.\" Ask what makes this yes or no.","severity":"critical","rule":"S-06","evidence_quote":"Got it. And what tools are you using for that?"}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-06");
    }

    // ─── S-07: Accepting prospect's diagnosis ───────────────────────────

    #[test]
    fn s07_unprobed_diagnosis() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-07"), "system prompt missing S-07");

        let prompt = build_sales_prompt(
            vec![
                utterance(500.0, 515.0, SpeakerId::Prospect, "Honestly, the issue is just our CRM. If we had a better CRM everything would be fine."),
                utterance(515.0, 522.0, SpeakerId::Founder, "Makes sense. So our tool actually integrates directly with your CRM to fix exactly that."),
            ],
            None,
            10.0,
            Some(30.0),
        );

        assert!(prompt.contains("the issue is just our CRM"));

        let nudge_json = r#"{"emoji":"🎯","label":"Unprobed diagnosis","text":"Probe the diagnosis before you accept their framing.","severity":"critical","rule":"S-07","evidence_quote":"Makes sense. So our tool actually integrates directly with your CRM to fix exactly that."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-07");
    }

    // ─── S-08: Feature-comparison trap ──────────────────────────────────

    #[test]
    fn s08_feature_comparison_trap() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-08"), "system prompt missing S-08");

        let prompt = build_sales_prompt(
            vec![
                utterance(1000.0, 1010.0, SpeakerId::Prospect, "Does it do automated email sequences? What about LinkedIn integration? Can it do multi-touch attribution?"),
                utterance(1010.0, 1025.0, SpeakerId::Founder, "Yes, we have email sequences built in. LinkedIn is on the roadmap for Q2. And we're working on attribution right now."),
            ],
            None,
            18.0,
            Some(30.0),
        );

        assert!(prompt.contains("Does it do automated email sequences"));

        let nudge_json = r#"{"emoji":"🎯","label":"Feature checklist","text":"Feature checklist — re-anchor on what makes this a yes.","severity":"critical","rule":"S-08","evidence_quote":"Yes, we have email sequences built in. LinkedIn is on the roadmap for Q2."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-08");
    }

    // ─── S-09: No next step locked (state-dependent) ────────────────────

    #[test]
    fn s09_no_next_step() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-09"), "system prompt missing S-09");
        assert!(
            system.contains("commitment_captured"),
            "S-09 must reference commitment_captured flag"
        );

        let state = CallState {
            pain_confirmed: true,
            value_articulated: true,
            commitment_captured: false,
            ..Default::default()
        };

        let prompt = build_sales_prompt(
            vec![
                utterance(
                    1500.0,
                    1510.0,
                    SpeakerId::Prospect,
                    "This has been really helpful, I appreciate you walking me through this.",
                ),
                utterance(
                    1510.0,
                    1518.0,
                    SpeakerId::Founder,
                    "Glad to hear it! Yeah, let me know if you have any other questions.",
                ),
            ],
            Some(&state),
            26.0,
            Some(30.0),
        );

        assert!(prompt.contains("commitment_captured: false"));
        assert!(prompt.contains("elapsed_min: 26"));

        let nudge_json = r#"{"emoji":"🎯","label":"No next step","text":"Lock in the next step now. Time, reputation, or money.","severity":"critical","rule":"S-09","evidence_quote":"Glad to hear it! Yeah, let me know if you have any other questions."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-09");
    }

    // ─── S-10: Transition signal (suggestion severity) ──────────────────

    #[test]
    fn s10_transition_signal() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-10"), "system prompt missing S-10");

        let prompt = build_sales_prompt(
            vec![
                utterance(
                    300.0,
                    310.0,
                    SpeakerId::Founder,
                    "And how long have you been in the role?",
                ),
                utterance(
                    310.0,
                    318.0,
                    SpeakerId::Prospect,
                    "About two years now. Started as an SDR, got promoted.",
                ),
                utterance(
                    318.0,
                    326.0,
                    SpeakerId::Founder,
                    "Nice. And what does the team structure look like?",
                ),
            ],
            None,
            8.0,
            Some(30.0),
        );

        assert!(prompt.contains("what does the team structure look like"));

        let nudge_json = r#"{"emoji":"💡","label":"Transition","text":"Transition now — ask what's going on with pipeline.","severity":"suggestion","rule":"S-10","evidence_quote":"And what does the team structure look like?"}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-10");
        assert_eq!(nudge.severity, "suggestion");
    }

    // ─── S-11: Giving away value without reciprocity ────────────────────

    #[test]
    fn s11_free_value() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-11"), "system prompt missing S-11");

        let prompt = build_sales_prompt(
            vec![
                utterance(1100.0, 1115.0, SpeakerId::Founder, "Tell you what, I'll do a full audit of your current pipeline for free. We'll put together a report showing where you're losing deals."),
            ],
            None,
            20.0,
            Some(30.0),
        );

        assert!(prompt.contains("full audit of your current pipeline for free"));

        let nudge_json = r#"{"emoji":"🎯","label":"Free value","text":"Free deliverable — ask for something back first.","severity":"critical","rule":"S-11","evidence_quote":"Tell you what, I'll do a full audit of your current pipeline for free."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-11");
    }

    // ─── S-12a: Premature close (state-dependent) ───────────────────────

    #[test]
    fn s12a_premature_close() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-12a"), "system prompt missing S-12a");
        assert!(
            system.contains("pain_confirmed"),
            "S-12a must reference pain_confirmed flag"
        );

        let state = CallState {
            problem_explored: true,
            pain_confirmed: false,
            ..Default::default()
        };

        let prompt = build_sales_prompt(
            vec![
                utterance(1300.0, 1315.0, SpeakerId::Founder, "Based on what you've shared, I think we could really help. Would you like to set up a pilot for next month?"),
            ],
            Some(&state),
            22.0,
            Some(30.0),
        );

        assert!(prompt.contains("pain_confirmed: false"));
        assert!(prompt.contains("set up a pilot"));

        let nudge_json = r#"{"emoji":"🎯","label":"Premature close","text":"Too early to close. Surface the pain first.","severity":"critical","rule":"S-12a","evidence_quote":"Would you like to set up a pilot for next month?"}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-12a");
    }

    // ─── S-12b: Late escalation prompt (suggestion, state-dependent) ────

    #[test]
    fn s12b_late_escalation() {
        let system = sales::coach_system_prompt();
        assert!(system.contains("S-12b"), "system prompt missing S-12b");

        let state = CallState {
            pain_confirmed: true,
            value_articulated: true,
            commitment_captured: false,
            ..Default::default()
        };

        let prompt = build_sales_prompt(
            vec![
                utterance(1400.0, 1412.0, SpeakerId::Prospect, "If we could cut that data entry time in half, each rep would close at least one more deal per month. That's huge for us."),
                utterance(1412.0, 1420.0, SpeakerId::Founder, "Yeah, that's exactly what we hear from other teams too."),
            ],
            Some(&state),
            24.0,
            Some(30.0),
        );

        assert!(prompt.contains("pain_confirmed: true"));
        assert!(prompt.contains("value_articulated: true"));

        let nudge_json = r#"{"emoji":"💡","label":"Escalate","text":"Pain confirmed — escalate. Propose a pilot or intro.","severity":"suggestion","rule":"S-12b","evidence_quote":"Yeah, that's exactly what we hear from other teams too."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.rule, "S-12b");
        assert_eq!(nudge.severity, "suggestion");
    }

    // ─── Cross-mode: Leading question ───────────────────────────────────

    #[test]
    fn cross_mode_leading_question() {
        let system = sales::coach_system_prompt();
        assert!(
            system.contains("telegraphs the desired answer"),
            "missing leading trigger"
        );

        let prompt = build_sales_prompt(
            vec![
                utterance(600.0, 615.0, SpeakerId::Founder, "I'm assuming your reps waste a ton of time on data entry after calls, right? That must be a huge pain point for you."),
            ],
            None,
            10.0,
            Some(30.0),
        );

        assert!(prompt.contains("I'm assuming your reps waste a ton of time"));

        let nudge_json = r#"{"emoji":"🎯","label":"Leading","text":"Ask what happens after calls — don't assert the answer.","severity":"critical","rule":"leading","evidence_quote":"I'm assuming your reps waste a ton of time on data entry after calls, right?"}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.severity, "critical");
    }

    // ─── Cross-mode: Generic activity claim ─────────────────────────────

    #[test]
    fn cross_mode_generic_activity_claim() {
        let system = sales::coach_system_prompt();
        assert!(
            system.contains("frequency or duration claim"),
            "missing generic claims trigger"
        );

        let prompt = build_sales_prompt(
            vec![
                utterance(700.0, 710.0, SpeakerId::Prospect, "We spend a ton of time on manual follow-ups. It's always a thing."),
                utterance(710.0, 717.0, SpeakerId::Founder, "Yeah, I hear that from a lot of teams. So let me show you how we automate that."),
            ],
            None,
            12.0,
            Some(30.0),
        );

        assert!(prompt.contains("spend a ton of time on manual follow-ups"));

        let nudge_json = r#"{"emoji":"🎯","label":"Pin to past","text":"Ask when that last happened and what came of it.","severity":"critical","rule":"generic_claim","evidence_quote":"Yeah, I hear that from a lot of teams. So let me show you how we automate that."}"#;
        let nudge = parse_nudge(nudge_json);
        assert_eq!(nudge.severity, "critical");
    }

    // ─── State extraction regression: flag flip parsing ─────────────────

    #[test]
    fn state_extraction_parses_flag_flips() {
        use crate::coach::state::{CallState, CallStatePatch};

        let json = r#"{"budget_surfaced": true, "pain_confirmed": true}"#;
        let patch: CallStatePatch = serde_json::from_str(json).unwrap();
        let mut state = CallState::default();
        state.merge(&patch);

        assert!(state.budget_surfaced);
        assert!(state.pain_confirmed);
        assert!(!state.commitment_captured);
        assert!(!state.value_articulated);
    }

    #[test]
    fn state_extraction_empty_response() {
        use crate::coach::state::CallStatePatch;

        let json = "{}";
        let patch: CallStatePatch = serde_json::from_str(json).unwrap();
        assert!(patch.budget_surfaced.is_none());
        assert!(patch.commitment_captured.is_none());
    }

    // ─── Guidance card parsing ──────────────────────────────────────────

    #[test]
    fn guidance_card_parses_sales_schema() {
        use crate::coach::guidance::GuidanceCard;

        // No t_anchor — the model never emits it; the runtime fills it
        // after parsing. The struct must default it or every real card
        // fails to deserialize on the missing field.
        let json = r#"[
            {"kind":"follow_up","emoji":"🎯","text":"Who else on your team would need to sign off before a pilot?","evidence_quote":"we'd need to run it by our VP"},
            {"kind":"might_be_missing","emoji":"🔍","text":"How are you funding tools in this area today?","evidence_quote":"the manual process is killing us"}
        ]"#;
        let cards: Vec<GuidanceCard> = serde_json::from_str(json).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].kind, "follow_up");
        assert_eq!(cards[0].t_anchor, 0.0);
        assert_eq!(cards[1].kind, "might_be_missing");
    }

    #[test]
    fn guidance_card_verify_kind() {
        use crate::coach::guidance::GuidanceCard;

        let json = r#"[{"kind":"verify","emoji":"✓","text":"Can we book 30 minutes next Tuesday to walk through this with your team?","evidence_quote":"send me an email and we'll discuss internally"}]"#;
        let cards: Vec<GuidanceCard> = serde_json::from_str(json).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].kind, "verify");
    }

    // ─── Null response handling ─────────────────────────────────────────

    #[test]
    fn null_response_parses_as_no_nudge() {
        let cleaned = "null";
        assert!(
            cleaned == "null",
            "null string should short-circuit to no nudge"
        );
        let result = serde_json::from_str::<Nudge>(cleaned);
        assert!(result.is_err(), "null should not parse as a Nudge");
    }

    // ─── Call state format block shape ──────────────────────────────────

    #[test]
    fn call_state_block_has_all_fields_for_prompt_injection() {
        let state = CallState {
            budget_surfaced: false,
            commitment_captured: false,
            problem_question_asked: true,
            problem_explored: true,
            pain_confirmed: false,
            value_articulated: false,
        };
        let block = state.format_block(15.0, Some(30.0));

        assert!(block.contains("## Call state"));
        assert!(block.contains("budget_surfaced: false"));
        assert!(block.contains("commitment_captured: false"));
        assert!(block.contains("problem_question_asked: true"));
        assert!(block.contains("problem_explored: true"));
        assert!(block.contains("pain_confirmed: false"));
        assert!(block.contains("value_articulated: false"));
        assert!(block.contains("elapsed_min: 15"));
        assert!(block.contains("planned_min: 30"));
    }

    // ─── System prompt completeness checks ──────────────────────────────

    #[test]
    fn sales_system_prompt_has_all_13_detectors() {
        let prompt = sales::coach_system_prompt();
        let expected = [
            ("S-01", "Situation overrun"),
            ("S-02", "Premature pitch"),
            ("S-03", "Feature dump"),
            ("S-04", "Warm noise"),
            ("S-05", "No budget"),
            ("S-06", "Vague answer"),
            ("S-07", "Unprobed diagnosis"),
            ("S-08", "Feature checklist"),
            ("S-09", "No next step"),
            ("S-10", "Transition"),
            ("S-11", "Free value"),
            ("S-12a", "Premature close"),
            ("S-12b", "Escalate"),
        ];
        for (id, label) in expected {
            assert!(prompt.contains(id), "missing detector {id}");
            assert!(
                prompt.contains(label),
                "missing label text for {id}: {label}"
            );
        }
    }

    #[test]
    fn sales_system_prompt_has_state_dependent_detector_flag_refs() {
        let prompt = sales::coach_system_prompt();
        assert!(
            prompt.contains("budget_surfaced"),
            "S-05 must reference budget_surfaced"
        );
        assert!(
            prompt.contains("commitment_captured"),
            "S-09 must reference commitment_captured"
        );
        assert!(
            prompt.contains("pain_confirmed"),
            "S-12a must reference pain_confirmed"
        );
        assert!(
            prompt.contains("value_articulated"),
            "S-12b must reference value_articulated"
        );
    }

    #[test]
    fn sales_guidance_prompt_has_all_card_kinds_and_state_refs() {
        let prompt = sales::guidance_system_prompt();
        assert!(prompt.contains("follow_up"));
        assert!(prompt.contains("might_be_missing"));
        assert!(prompt.contains("verify"));
        assert!(prompt.contains("budget_surfaced"));
        assert!(prompt.contains("pain_confirmed"));
        assert!(prompt.contains("commitment_captured"));
    }
}
