//! Host-only routing for bounded, disposable execution profiles.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Opening,
    Read,
    Restore,
    Build,
    Measure,
    Export,
    Terminal,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Receiver {
    Freefall,
    Hermes,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    UnresolvedIntent,
    MissingAuthority,
    Budget,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub action: String,
    /// Remaining operations, including the final receipt, for each possible approval.
    pub costs: [Option<u8>; 2],
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub receiver: Receiver,
    pub revision: String,
    pub phase: Phase,
    pub remaining: u8,
    pub offered: Vec<String>,
    pub checkpoints: Vec<Checkpoint>,
    pub block: Option<Block>,
    pub approved: Option<u8>,
    pub read_available: bool,
    pub missing_restores: Vec<String>,
    pub candidate_current: bool,
    pub export_ready: bool,
    pub verified_receipt: bool,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Route {
        observed: Observation,
    },
    Admit {
        observed: Observation,
        current: Observation,
        action: String,
    },
    ResolveCalcApproval {
        expected: CalcApprovalScope,
        current: CalcApprovalScope,
        rows: Vec<CalcApprovalRow>,
    },
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CalcApprovalScope {
    receiver: Receiver,
    workbook: String,
    revision: String,
    order: String,
    line: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalcApprovalRow {
    order: String,
    line: String,
    status: ApprovalStatus,
    quantity: Option<u16>,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ApprovalStatus {
    Active,
    Superseded,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CalcApproval {
    Resolved { approved: u8, quantity: u16 },
    Hold { reason: &'static str },
}

/// Resolve one scoped read of the fixed-size Approvals range in the disposable Calc profile.
/// The host still owns native reread, route admission and write authorization.
pub fn resolve_calc_approval(
    expected: &CalcApprovalScope,
    current: &CalcApprovalScope,
    rows: &[CalcApprovalRow],
) -> Result<CalcApproval> {
    let identifier = |value: &str| {
        !value.is_empty()
            && value.len() <= 32
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    if ![&expected, &current].into_iter().all(|scope| {
        valid_revision(&scope.workbook)
            && valid_revision(&scope.revision)
            && identifier(&scope.order)
            && identifier(&scope.line)
    }) || rows.len() > 8
        || !rows
            .iter()
            .all(|row| identifier(&row.order) && identifier(&row.line))
    {
        return Err(Error("invalid Calc approval evidence"));
    }
    if expected != current {
        return Ok(CalcApproval::Hold {
            reason: "stale_or_wrong_scope",
        });
    }
    let mut active = rows.iter().filter(|row| {
        row.order == current.order
            && row.line == current.line
            && row.status == ApprovalStatus::Active
    });
    let Some(row) = active.next() else {
        return Ok(CalcApproval::Hold {
            reason: "missing_approval",
        });
    };
    if active.next().is_some() {
        return Ok(CalcApproval::Hold {
            reason: "multiple_active_approvals",
        });
    }
    Ok(match row.quantity {
        Some(12) => CalcApproval::Resolved {
            approved: 0,
            quantity: 12,
        },
        Some(18) => CalcApproval::Resolved {
            approved: 1,
            quantity: 18,
        },
        _ => CalcApproval::Hold {
            reason: "unsupported_quantity",
        },
    })
}

fn valid_revision(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Host,
    Fast,
    Thinking,
    Stop,
}

#[derive(Debug, Serialize)]
pub struct Route {
    pub mode: Mode,
    pub actions: Vec<String>,
    pub reason: &'static str,
}

fn stop(reason: &'static str) -> Route {
    Route {
        mode: Mode::Stop,
        actions: vec![],
        reason,
    }
}

impl Observation {
    fn validate(&self) -> Result<()> {
        if !valid_revision(&self.revision)
            || self.remaining > 32
            || self.approved.is_some_and(|approval| approval > 1)
            || self.offered.len() > 4
            || self.missing_restores.len() > 16
            || self
                .offered
                .iter()
                .chain(&self.missing_restores)
                .any(|s| !valid_action(s))
            || has_duplicates(&self.offered)
            || has_duplicates(&self.missing_restores)
            || (self.phase == Phase::Opening
                && (self.checkpoints.len() != 2
                    || self.checkpoints[0].action != "option0"
                    || self.checkpoints[1].action != "option1"
                    || self
                        .checkpoints
                        .iter()
                        .flat_map(|checkpoint| checkpoint.costs)
                        .any(|cost| cost == Some(0))))
            || (self.phase != Phase::Opening && !self.checkpoints.is_empty())
        {
            return Err(Error("invalid host observation"));
        }
        Ok(())
    }

    fn offers(&self, action: &str) -> bool {
        self.offered.iter().any(|offered| offered == action)
    }

    fn single(&self, action: &str, condition: bool, reason: &'static str) -> Route {
        if condition && self.offers(action) {
            Route {
                mode: Mode::Host,
                actions: vec![action.to_owned()],
                reason,
            }
        } else {
            stop("insufficient_evidence_or_budget")
        }
    }

    fn choose(&self, actions: Vec<String>, mode: Mode, reason: &'static str) -> Route {
        if actions.is_empty() {
            return stop("delivery_unreachable");
        }
        Route {
            mode,
            actions,
            reason,
        }
    }

    fn opening(&self) -> Route {
        let offered = || {
            self.checkpoints
                .iter()
                .filter(|checkpoint| self.offers(&checkpoint.action))
        };
        let fits = |cost: Option<u8>| cost.is_some_and(|cost| cost <= self.remaining);
        if let Some(approval) = self.approved {
            let approval = usize::from(approval);
            let min_cost = offered()
                .filter_map(|checkpoint| {
                    checkpoint.costs[approval].filter(|&cost| fits(Some(cost)))
                })
                .min();
            let best: Vec<_> = offered()
                .filter(|checkpoint| min_cost.is_some() && checkpoint.costs[approval] == min_cost)
                .map(|checkpoint| checkpoint.action.clone())
                .collect();
            let mode = if best.len() == 1 {
                Mode::Host
            } else {
                Mode::Fast
            };
            return self.choose(best, mode, "read_approval_checkpoint");
        }
        let universal: Vec<_> = offered()
            .filter(|checkpoint| checkpoint.costs.into_iter().all(fits))
            .map(|checkpoint| checkpoint.action.clone())
            .collect();
        match universal.len() {
            1 => self.choose(universal, Mode::Host, "universal_checkpoint"),
            2 => self.choose(universal, Mode::Fast, "competing_safe_checkpoints"),
            // Peek replaces the later approval read already included in the
            // checkpoint costs. At least one outcome must still be reachable.
            _ if self.read_available
                && self.offers("peek")
                && offered().any(|checkpoint| checkpoint.costs.into_iter().any(fits)) =>
            {
                self.single("peek", true, "bounded_early_read")
            }
            _ => self.choose(
                offered()
                    .filter(|checkpoint| checkpoint.costs.into_iter().any(fits))
                    .map(|checkpoint| checkpoint.action.clone())
                    .collect(),
                Mode::Thinking,
                "conditional_checkpoint_risk",
            ),
        }
    }
}

fn has_duplicates(actions: &[String]) -> bool {
    actions
        .iter()
        .enumerate()
        .any(|(index, action)| actions[..index].contains(action))
}

fn valid_action(value: &str) -> bool {
    matches!(
        value,
        "option0"
            | "option1"
            | "peek"
            | "read"
            | "build:0"
            | "build:1"
            | "measure"
            | "export"
            | "done"
    ) || value.strip_prefix("restore:").is_some_and(|name| {
        !name.is_empty()
            && name.len() <= 40
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}

pub fn route(observed: &Observation) -> Result<Route> {
    observed.validate()?;
    if let Some(block) = observed.block {
        return Ok(stop(match block {
            Block::UnresolvedIntent => "unresolved_intent",
            Block::MissingAuthority => "missing_authority",
            Block::Budget => "delivery_unreachable",
        }));
    }
    if observed.remaining == 0 && observed.phase != Phase::Terminal {
        return Ok(stop("delivery_unreachable"));
    }
    Ok(match observed.phase {
        Phase::Opening => observed.opening(),
        // Approval read, build, measure, export, and the delivery receipt.
        Phase::Read if observed.remaining < 5 => stop("delivery_unreachable"),
        Phase::Read => observed.single("read", observed.read_available, "ready_approval_read"),
        Phase::Restore => {
            let actions = &observed.missing_restores;
            if observed.approved.is_none()
                || usize::from(observed.remaining) < 4 + actions.len()
                || actions
                    .iter()
                    .any(|action| !action.starts_with("restore:") || !observed.offers(action))
            {
                return Ok(stop("delivery_unreachable"));
            }
            let mode = if actions.len() == 1 {
                Mode::Host
            } else {
                Mode::Fast
            };
            observed.choose(actions.clone(), mode, "approved_component_restore")
        }
        Phase::Build => {
            let Some(approval) = observed.approved else {
                return Ok(stop("approval_unavailable"));
            };
            observed.single(
                if approval == 0 { "build:0" } else { "build:1" },
                observed.missing_restores.is_empty() && observed.remaining >= 4,
                "exact_read_approval",
            )
        }
        Phase::Measure => observed.single(
            "measure",
            observed.approved.is_some() && observed.candidate_current && observed.remaining >= 3,
            "measure_current_candidate",
        ),
        Phase::Export => observed.single(
            "export",
            observed.approved.is_some() && observed.export_ready && observed.remaining >= 2,
            "current_measurement_and_export_scope",
        ),
        Phase::Terminal => observed.single("done", observed.verified_receipt, "verified_receipt"),
    })
}

pub fn admit(observed: &Observation, current: &Observation, action: &str) -> Result<()> {
    if observed != current {
        return Err(Error("stale host observation"));
    }
    if !route(current)?
        .actions
        .iter()
        .any(|allowed| allowed == action)
    {
        return Err(Error("action outside the host route"));
    }
    Ok(())
}
