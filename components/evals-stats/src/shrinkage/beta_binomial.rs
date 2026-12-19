use super::{BetaBinomialPrior, Shrinkage};

const MIN_LOG_CONCENTRATION: f64 = -14.0;
const MAX_LOG_CONCENTRATION: f64 = 18.42; // Approximately 10^8.

#[derive(Clone, Copy)]
struct Counts {
    events: f64,
    failures: f64,
}

impl Counts {
    fn trials(self) -> f64 {
        self.events + self.failures
    }

    fn from_stratum((events, trials, deff): (f64, f64, f64)) -> Option<Self> {
        if trials <= 0.0 || !trials.is_finite() || !(0.0..=trials).contains(&events) {
            return None;
        }
        let deff = if events == 0.0 || events == trials {
            1.0
        } else {
            deff.max(1.0)
        };
        deff.is_finite()
            .then_some(Self {
                events: events / deff,
                failures: (trials - events) / deff,
            })
            .filter(|cell| cell.trials() > 0.0)
    }
}

/// Log-gamma increment and its first two derivatives with respect to x.
/// Recurrence shifts x to the range of Stirling's expansion. Computing the
/// increment directly avoids subtracting nearly equal log-gammas at high concentration.
fn gamma_increment(mut x: f64, count: f64) -> [f64; 3] {
    let mut shift = [0.0; 3];
    while x < 10.0 {
        let y = x + count;
        let inv_diff = (count / y) / x;
        shift[0] -= (count / x).ln_1p();
        shift[1] += inv_diff;
        shift[2] -= inv_diff * (1.0 / x + 1.0 / y);
        x += 1.0;
    }
    // Stirling corrections for log-gamma, digamma and trigamma.
    let correction = |inv: f64| {
        let s = inv * inv;
        [
            inv * (1.0 / 12.0 - s * (1.0 / 360.0 - s * (1.0 / 1260.0 - s / 1680.0))),
            -0.5 * inv - s * (1.0 / 12.0 - s * (1.0 / 120.0 - s * (1.0 / 252.0 - s / 240.0))),
            s * (0.5 + inv * (1.0 / 6.0 - s * (1.0 / 30.0 - s * (1.0 / 42.0 - s / 30.0)))),
        ]
    };
    let y = x + count;
    let log_ratio = (count / x).ln_1p();
    let lower = correction(1.0 / x);
    let upper = correction(1.0 / y);
    [
        (y - 0.5) * log_ratio + count * (x.ln() - 1.0) + (upper[0] - lower[0]) + shift[0],
        log_ratio + (upper[1] - lower[1]) + shift[1],
        -(count / y) / x + (upper[2] - lower[2]) + shift[2],
    ]
}

struct Likelihood {
    value: f64,
    gradient: [f64; 2],
    // Hessian entries for mean, cross term, and concentration, respectively.
    hessian: [f64; 3],
    prior: BetaBinomialPrior,
}

impl Likelihood {
    fn at([log_odds, log_concentration]: [f64; 2], strata: &[Counts]) -> Self {
        let p = 1.0 / (1.0 + (-log_odds).exp());
        let concentration = log_concentration.exp();
        let alpha = p * concentration;
        let beta = (1.0 - p) * concentration;
        let mut value = 0.0;
        let mut g_alpha = 0.0;
        let mut g_beta = 0.0;
        let mut h_alpha = 0.0;
        let mut h_beta = 0.0;
        let mut h_total = 0.0;
        for &observed in strata {
            let [la, ga, ha] = gamma_increment(alpha, observed.events);
            let [lb, gb, hb] = gamma_increment(beta, observed.failures);
            let [lt, gt, ht] = gamma_increment(concentration, observed.trials());
            value += la + lb - lt;
            g_alpha += ga - gt;
            g_beta += gb - gt;
            h_alpha += ha;
            h_beta += hb;
            h_total += ht;
        }

        // Transform the score and Hessian from alpha/beta to logit(mean)
        // and log(concentration), where the two directions are better scaled.
        let dp = concentration * p * (1.0 - p);
        let g_mean = dp * (g_alpha - g_beta);
        let g_concentration = alpha * g_alpha + beta * g_beta;
        Self {
            value,
            gradient: [g_mean, g_concentration],
            hessian: [
                dp.powi(2) * (h_alpha + h_beta) + (1.0 - 2.0 * p) * g_mean,
                dp * (alpha * h_alpha - beta * h_beta) + g_mean,
                alpha.powi(2) * h_alpha + beta.powi(2) * h_beta - concentration.powi(2) * h_total
                    + g_concentration,
            ],
            prior: BetaBinomialPrior { alpha, beta },
        }
    }

    fn newton_step(&self) -> Option<[f64; 2]> {
        let [m, cross, c] = self.hessian;
        let det = m * c - cross.powi(2);
        let [gm, gc] = self.gradient;
        (m < 0.0 && det > 0.0).then_some([(cross * gc - c * gm) / det, (cross * gm - m * gc) / det])
    }
}

fn moment_start(strata: &[Counts], p: f64) -> [f64; 2] {
    let n = strata.len() as f64;
    let rates = || strata.iter().map(|cell| cell.events / cell.trials());
    let mean = rates().sum::<f64>() / n;
    let spread = rates().map(|rate| (rate - mean).powi(2)).sum::<f64>() / (n - 1.0);
    let inverse_trials = strata.iter().map(|cell| 1.0 / cell.trials()).sum::<f64>() / n;
    let rho = ((spread / (p * (1.0 - p)) - inverse_trials) / (1.0 - inverse_trials).max(0.05))
        .clamp(0.05, 0.95);
    [(p / (1.0 - p)).ln(), (1.0 / rho - 1.0).ln()]
}

fn fit(strata: &[Counts]) -> Option<BetaBinomialPrior> {
    let events = strata.iter().map(|cell| cell.events).sum::<f64>();
    let failures = strata.iter().map(|cell| cell.failures).sum::<f64>();
    let p = events / (events + failures);
    if !(p > 0.0 && p < 1.0) {
        return None;
    }
    let binomial_limit = events * p.ln() + failures * (-p).ln_1p();
    let mut parameters = moment_start(strata, p);
    let mut state = Likelihood::at(parameters, strata);
    let roundoff = 32.0 * f64::EPSILON * (1.0 + binomial_limit.abs());

    for _ in 0..100 {
        let gradient = f64::hypot(state.gradient[0], state.gradient[1]);
        let newton = state.newton_step();
        if let Some(step) = newton
            && gradient < 1e-7
            && f64::hypot(step[0], step[1]) < 1e-7
        {
            // A stationary point must improve on the infinite-concentration limit.
            return (state.value > binomial_limit + roundoff).then_some(state.prior);
        }
        let mut step = newton.unwrap_or_else(|| {
            [
                state.gradient[0] / (-state.hessian[0]).max(1.0),
                state.gradient[1] / (-state.hessian[2]).max(1.0),
            ]
        });
        let scale = step[0].abs().max(step[1].abs()).max(2.0) / 2.0;
        step = step.map(|entry| entry / scale);
        let slope = state.gradient[0] * step[0] + state.gradient[1] * step[1];
        let (candidate, next) = (0..30).find_map(|halvings| {
            let scale = 0.5_f64.powi(halvings);
            let candidate = [
                parameters[0] + scale * step[0],
                parameters[1] + scale * step[1],
            ];
            if candidate[0].abs() >= 25.0
                || !(MIN_LOG_CONCENTRATION..MAX_LOG_CONCENTRATION).contains(&candidate[1])
            {
                return None;
            }
            let next = Likelihood::at(candidate, strata);
            let enough_improvement = next.value >= state.value + 1e-4 * scale * slope;
            let near_stationary = newton.is_some()
                && (next.value - state.value).abs() <= roundoff
                && f64::hypot(next.gradient[0], next.gradient[1]) < gradient;
            (enough_improvement || near_stationary).then_some((candidate, next))
        })?;
        parameters = candidate;
        state = next;
    }
    None
}

/// Fit a beta-binomial prior to fractional effective counts from
/// `(events, trials, design_effect)` strata and return posterior means.
#[must_use]
pub fn eb_beta_binomial(strata: &[(f64, f64, f64)]) -> Shrinkage<BetaBinomialPrior> {
    let counts: Vec<_> = strata.iter().copied().map(Counts::from_stratum).collect();
    let valid: Vec<_> = counts.iter().flatten().copied().collect();
    if valid.len() < 3 {
        return Shrinkage::unsupported();
    }
    let Some(prior) = fit(&valid) else {
        return Shrinkage::unsupported();
    };
    let shrunk = counts
        .iter()
        .map(|cell| {
            cell.map(|cell| {
                (cell.events + prior.alpha) / (cell.trials() + prior.alpha + prior.beta)
            })
        })
        .collect();
    Shrinkage::fitted(prior, shrunk)
}
