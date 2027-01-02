#![forbid(unsafe_code)]

use hostpair::{judge, Arm, Plan, Sample, Verdict};
use std::{
    env,
    io::{self, Read},
    process::ExitCode,
};

const USAGE: &str = "hostpair HOSTS ROUNDS lower|higher BUDGET_PERCENT [allow|warn|deny]\n\
                     stdin: host<TAB>round<TAB>a|repeat|b<TAB>build<TAB>value|!reason";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

fn parse(line: &str) -> Option<Sample<'_>> {
    let mut f = line.split('\t');
    let host = f.next()?.parse().ok()?;
    let round = f.next()?.parse().ok()?;
    let arm = match f.next()? {
        "a" => Arm::Control,
        "repeat" => Arm::Repeat,
        "b" => Arm::Candidate,
        _ => return None,
    };
    let build = f.next()?;
    let token = f.next()?;
    let value = match token.strip_prefix('!') {
        Some(reason) => Err(reason),
        None => Ok(token.parse().ok()?),
    };
    f.next().is_none().then_some(Sample {
        host,
        round,
        arm,
        build,
        value,
    })
}

fn run(args: &[String]) -> Result<u8, String> {
    let (hosts, rounds, direction, budget, level) = match args {
        [h, r, d, b] => (h, r, d, b, "deny"),
        [h, r, d, b, level] => (h, r, d, b, level.as_str()),
        _ => return Err(USAGE.into()),
    };
    let plan = Plan {
        hosts: hosts.parse().map_err(|_| "invalid host count")?,
        rounds: rounds.parse().map_err(|_| "invalid round count")?,
        smaller_is_better: match direction.as_str() {
            "lower" => true,
            "higher" => false,
            _ => return Err("direction must be lower or higher".into()),
        },
        budget: budget.parse::<f64>().map_err(|_| "invalid budget")? / 100.0,
    };
    if !matches!(level, "allow" | "warn" | "deny") {
        return Err("level must be allow, warn or deny".into());
    }
    let mut input = String::new();
    io::stdin()
        .lock()
        .take(MAX_BYTES + 1)
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() as u64 > MAX_BYTES {
        return Err("input exceeds 16 MiB".into());
    }
    let mut error = None;
    let rows = input
        .lines()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .map_while(|(i, s)| {
            let row = parse(s);
            if row.is_none() {
                error = Some(i + 1);
            }
            row
        });
    let report = judge(plan, rows);
    if let Some(line) = error {
        return Err(format!("malformed sample on line {line}"));
    }
    if let Some(message) = report.error {
        return Err(message.into());
    }
    println!(
        "{} clean={} losses={} loss_votes_needed={}",
        report.verdict.as_str(),
        report.clean,
        report.losses,
        report.loss_votes_needed
    );
    println!("host\tmatched\tmissing\trejected\tdisagreements\tcost_ratio\tvote\trejected_samples");
    for (i, host) in report.hosts.iter().enumerate() {
        let ratio = host
            .ratio
            .map(|v| format!("{v:.6}"))
            .unwrap_or_else(|| "-".into());
        let vote = host.vote.unwrap_or(Verdict::Inconclusive).as_str();
        let reasons = host
            .reasons
            .iter()
            .map(|(r, n)| format!("{r}:{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "{}\t{}\t{}\t{}\t{}\t{ratio}\t{vote}\t{reasons}",
            i + 1,
            host.matched,
            host.missing,
            host.rejected,
            host.disagreements
        );
    }
    let code = match report.verdict {
        Verdict::Pass => 0,
        Verdict::Loss => 1,
        Verdict::Inconclusive => 2,
        Verdict::Invalid => unreachable!("invalid reports contain an error"),
    };
    if code != 0 && level == "warn" {
        eprintln!("warning: {}", report.verdict.as_str());
    }
    Ok(if level == "deny" { code } else { 0 })
}

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args == ["--help"] {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(code) => code.into(),
        Err(error) => {
            println!("invalid");
            eprintln!("error: {error}");
            3.into()
        }
    }
}
