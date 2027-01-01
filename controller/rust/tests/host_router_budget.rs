use time_stone_controller::host_router::{
    Checkpoint, Mode, Observation, Phase, Receiver, admit, route,
};

const RECEIVERS: [Receiver; 2] = [Receiver::Freefall, Receiver::Hermes];

fn observation(receiver: Receiver, phase: Phase, remaining: u8) -> Observation {
    Observation {
        receiver,
        revision: "a".repeat(64),
        phase,
        remaining,
        offered: vec![],
        checkpoints: vec![],
        block: None,
        approved: None,
        read_available: true,
        missing_restores: vec![],
        candidate_current: false,
        export_ready: false,
        verified_receipt: false,
    }
}

fn opening(receiver: Receiver, remaining: u8, costs: [[Option<u8>; 2]; 2]) -> Observation {
    let mut observation = observation(receiver, Phase::Opening, remaining);
    observation.offered = ["option0", "option1", "peek"].map(str::to_owned).to_vec();
    observation.checkpoints = costs
        .into_iter()
        .enumerate()
        .map(|(index, costs)| Checkpoint {
            action: format!("option{index}"),
            costs,
        })
        .collect();
    observation
}

#[test]
fn peek_requires_a_reachable_offered_checkpoint() {
    for receiver in RECEIVERS {
        let costs = [[Some(6), None], [None, Some(7)]];
        for remaining in [5, 6] {
            let mut unreachable = opening(receiver, remaining, costs);
            if remaining == 6 {
                // The only feasible checkpoint is unavailable in this case.
                unreachable.offered.retain(|action| action != "option0");
            }
            let decision = route(&unreachable).unwrap();
            assert_eq!(decision.mode, Mode::Stop);
            assert_eq!(decision.reason, "delivery_unreachable");
            assert!(decision.actions.is_empty());
            assert!(admit(&unreachable, &unreachable, "peek").is_err());
        }
        let reachable = opening(receiver, 6, costs);
        let decision = route(&reachable).unwrap();
        assert_eq!(decision.mode, Mode::Host);
        assert_eq!(decision.actions, ["peek"]);
        assert!(admit(&reachable, &reachable, "peek").is_ok());

        // The first read used one slot and removed the later read from the
        // checkpoint costs. A route that exactly fit still fits now.
        let mut after_peek = opening(receiver, 5, [[Some(5), None], [None, Some(6)]]);
        after_peek.approved = Some(0);
        after_peek.offered.retain(|action| action != "peek");
        assert_eq!(route(&after_peek).unwrap().actions, ["option0"]);
    }
}

#[test]
fn peek_preserves_universal_checkpoint_and_thinking_routes() {
    for receiver in RECEIVERS {
        let universal = opening(receiver, 6, [[Some(6), Some(6)], [None, Some(6)]]);
        assert_eq!(route(&universal).unwrap().actions, ["option0"]);

        let mut conditional = opening(receiver, 6, [[Some(6), None], [None, Some(6)]]);
        conditional.read_available = false;
        let decision = route(&conditional).unwrap();
        assert_eq!(decision.mode, Mode::Thinking);
        assert_eq!(decision.actions, ["option0", "option1"]);
        assert!(admit(&conditional, &conditional, "peek").is_err());
    }
}

#[test]
fn read_preserves_the_minimum_delivery_budget() {
    for receiver in RECEIVERS {
        let mut observed = observation(receiver, Phase::Read, 4);
        observed.offered = vec!["read".into()];
        assert_eq!(route(&observed).unwrap().reason, "delivery_unreachable");
        assert!(admit(&observed, &observed, "read").is_err());

        observed.remaining = 5;
        assert_eq!(route(&observed).unwrap().actions, ["read"]);
        assert!(admit(&observed, &observed, "read").is_ok());
    }
}

#[test]
fn invalid_costs_and_duplicate_restores_do_not_create_routes() {
    for receiver in RECEIVERS {
        let impossible = opening(receiver, 6, [[Some(0), Some(6)], [None, None]]);
        assert!(route(&impossible).is_err());
        assert!(admit(&impossible, &impossible, "option0").is_err());

        let mut restores = observation(receiver, Phase::Restore, 6);
        restores.offered = vec!["restore:table".into()];
        restores.missing_restores = vec!["restore:table".into(), "restore:table".into()];
        restores.approved = Some(0);
        assert!(route(&restores).is_err());
        assert!(admit(&restores, &restores, "restore:table").is_err());
        restores.missing_restores.pop();
        assert_eq!(route(&restores).unwrap().actions, ["restore:table"]);
    }
}
