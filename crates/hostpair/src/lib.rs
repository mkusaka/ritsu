//! Judge a single predeclared workload and metric from matched A/A-repeat/B rounds.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Pass,
    Loss,
    Inconclusive,
    Invalid,
}

impl Verdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Loss => "loss",
            Self::Inconclusive => "inconclusive",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// Number of independent hosts, identified by the integers 1 through `hosts`.
    pub hosts: usize,
    /// Number of planned rounds per host, numbered 1 through `rounds`.
    pub rounds: usize,
    pub smaller_is_better: bool,
    /// Maximum multiplicative increase in cost, minus one; 0.02 means 2%.
    pub budget: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum Arm {
    Control,
    Repeat,
    Candidate,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample<'a> {
    pub host: usize,
    pub round: usize,
    pub arm: Arm,
    /// Stable executable identifier supplied by the collector (e.g. an artifact hash).
    pub build: &'a str,
    /// A positive observation, or a short rejection reason from the collector.
    pub value: Result<f64, &'a str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Host {
    pub matched: usize,
    pub missing: usize,
    pub rejected: usize,
    pub disagreements: usize,
    pub reasons: BTreeMap<String, usize>,
    /// Median cost ratio among complete valid rounds; descriptive even for excluded hosts.
    pub ratio: Option<f64>,
    pub vote: Option<Verdict>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub verdict: Verdict,
    /// Ordered by host identifier, including all hosts without any samples.
    pub hosts: Vec<Host>,
    pub clean: usize,
    pub losses: usize,
    pub loss_votes_needed: usize,
    pub error: Option<&'static str>,
}

/// A loss threshold computed over the full plan, not the subset that reported.
fn loss_votes_needed(n: usize) -> usize {
    let mut term = 2_f64.powi(-(n as i32));
    let mut tail = term;
    for k in (1..=n).rev() {
        term *= k as f64 / (n - k + 1) as f64;
        tail += term;
        if tail > 0.05 {
            return k;
        }
    }
    unreachable!("the binomial probabilities sum to one")
}

fn log_ratio(numerator: f64, denominator: f64) -> f64 {
    let ratio = numerator / denominator;
    if ratio.is_normal() {
        ratio.ln()
    } else {
        numerator.ln() - denominator.ln()
    }
}

/// Judge trusted collector records. Independent hosts and genuine executable identities
/// are caller obligations; this function cannot validate scheduling or measure CPU.
/// A record error returns `Invalid`, not the verdict of an arbitrarily retained subset.
pub fn judge<'a>(plan: Plan, samples: impl IntoIterator<Item = Sample<'a>>) -> Report {
    let invalid = |error| Report {
        verdict: Verdict::Invalid,
        hosts: Vec::new(),
        clean: 0,
        losses: 0,
        loss_votes_needed: 0,
        error: Some(error),
    };
    if !(5..=256).contains(&plan.hosts)
        || !(5..=100).contains(&plan.rounds)
        || !plan.budget.is_finite()
        || plan.budget < 0.0
    {
        return invalid("invalid plan");
    }
    let mut rows = vec![[None; 3]; plan.hosts * plan.rounds];
    let mut builds = vec![[None; 2]; plan.hosts];
    for sample in samples {
        let Sample {
            host,
            round,
            arm,
            build,
            value,
        } = sample;
        if !(1..=plan.hosts).contains(&host) || !(1..=plan.rounds).contains(&round) {
            return invalid("sample outside the plan");
        }
        if build.is_empty() || build.chars().any(char::is_whitespace) {
            return invalid("build identifier must be one nonempty token");
        }
        if match value {
            Ok(v) => !v.is_finite() || v <= 0.0,
            Err(reason) => reason.is_empty() || reason.chars().any(char::is_whitespace),
        } {
            return invalid("invalid sample value or rejection reason");
        }
        let arm = arm as usize;
        let slot = &mut rows[(host - 1) * plan.rounds + round - 1][arm];
        if slot.replace(value).is_some() {
            return invalid("duplicate sample");
        }
        let key = &mut builds[host - 1][usize::from(arm == Arm::Candidate as usize)];
        if *key.get_or_insert(build) != build {
            return invalid("an executable changed within a host or its control repeat differs");
        }
    }
    let budget = (1.0 + plan.budget).ln();
    let drift = 1.03_f64.ln();
    let mut hosts = Vec::with_capacity(plan.hosts);
    for rounds in rows.chunks_exact(plan.rounds) {
        let mut host = Host::default();
        let mut effects = Vec::with_capacity(plan.rounds);
        for &round in rounds {
            for reason in round.iter().filter_map(|r| r.as_ref()?.as_ref().err()) {
                *host.reasons.entry((*reason).to_owned()).or_default() += 1;
            }
            match round {
                [Some(Ok(a)), Some(Ok(b)), Some(Ok(c))] => {
                    host.disagreements += usize::from(log_ratio(a.max(b), a.min(b)) > drift);
                    effects.push(if plan.smaller_is_better {
                        (log_ratio(c, a) + log_ratio(c, b)) * 0.5
                    } else {
                        (log_ratio(a, c) + log_ratio(b, c)) * 0.5
                    });
                }
                _ if round.iter().any(|r| matches!(r, Some(Err(_)))) => host.rejected += 1,
                _ => host.missing += 1,
            }
        }
        host.matched = effects.len();
        if !effects.is_empty() {
            effects.sort_unstable_by(f64::total_cmp);
            let mid = effects.len() / 2;
            host.ratio = Some((effects[mid] * 0.5 + effects[(effects.len() - 1) / 2] * 0.5).exp());
        }
        if host.matched * 5 >= plan.rounds * 4 && host.disagreements * 5 <= host.matched {
            let worse = effects.iter().filter(|&&x| x > budget).count();
            host.vote = if worse * 4 >= host.matched * 3 {
                Some(Verdict::Loss)
            } else if (host.matched - worse) * 4 >= host.matched * 3 {
                Some(Verdict::Pass)
            } else {
                None
            };
        }
        hosts.push(host);
    }
    let clean = hosts
        .iter()
        .filter(|h| h.vote == Some(Verdict::Pass))
        .count();
    let losses = hosts
        .iter()
        .filter(|h| h.vote == Some(Verdict::Loss))
        .count();
    let loss_votes_needed = loss_votes_needed(plan.hosts);
    let verdict = if losses >= loss_votes_needed {
        Verdict::Loss
    } else if clean * 10 >= plan.hosts * 9 && losses == 0 {
        Verdict::Pass
    } else {
        Verdict::Inconclusive
    };
    Report {
        verdict,
        hosts,
        clean,
        losses,
        loss_votes_needed,
        error: None,
    }
}
