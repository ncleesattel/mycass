//! Smooth primary figure as orthonormal Zernike polynomials.
//!
//! The finite-element sag is a height at each mesh node. A ray needs a height
//! and a slope, so the nodes are fitted with Zernike polynomials on the unit
//! disk (ANSI Z80.28 order). Coefficients are millimetres of surface, added
//! to the conic along z in the mirror frame.

/// Highest radial order. Order 10 is 66 terms, enough for the smooth bending
/// of a plate on a handful of pads.
pub const N_MAX: u32 = 10;
/// Number of Zernike terms through [`N_MAX`].
pub const NTERMS: usize = ((N_MAX + 1) * (N_MAX + 2) / 2) as usize;

const fn factorials() -> [f64; 24] {
    let mut f = [1.0; 24];
    let mut i = 1;
    while i < 24 {
        f[i] = f[i - 1] * i as f64;
        i += 1;
    }
    f
}

const FACT: [f64; 24] = factorials();

/// Surface error of the primary, in the mirror's local frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PrimaryFigure {
    /// Normalisation radius, millimetres. ρ = 1 at this radius.
    pub radius_mm: f64,
    coeff: Vec<f64>,
    /// Area-weighted RMS of the finite-element residual after piston and tilt, nm.
    pub rms_nm: f64,
    pub pv_nm: f64,
    /// Same residual with the best-fit curvature removed, nm.
    pub rms_refocus_nm: f64,
    pub pv_refocus_nm: f64,
    /// RMS of (Zernike surface − nodal sag), nm. Small means the polynomial
    /// followed the plate.
    pub fit_residual_nm: f64,
}

impl PrimaryFigure {
    /// A figure with the given coefficients. Missing terms are zero.
    pub fn from_coefficients(radius_mm: f64, coeff: Vec<f64>) -> Self {
        let mut c = vec![0.0; NTERMS];
        for (i, value) in coeff.into_iter().take(NTERMS).enumerate() {
            c[i] = value;
        }
        Self {
            radius_mm,
            coeff: c,
            rms_nm: 0.0,
            pv_nm: 0.0,
            rms_refocus_nm: 0.0,
            pv_refocus_nm: 0.0,
            fit_residual_nm: 0.0,
        }
    }

    /// Least-squares fit of `sag_mm` at `nodes_mm`. Areas weight the nodes.
    /// The RMS figures are stored for the readout; they are not recomputed.
    pub fn fit(
        radius_mm: f64,
        nodes_mm: &[[f64; 2]],
        area: &[f64],
        sag_mm: &[f64],
        rms_nm: f64,
        pv_nm: f64,
        rms_refocus_nm: f64,
        pv_refocus_nm: f64,
    ) -> Result<Self, String> {
        if radius_mm <= 0.0 {
            return Err("The Zernike radius must be positive.".into());
        }
        if nodes_mm.len() != sag_mm.len() || nodes_mm.len() != area.len() {
            return Err("The sag, the nodes and the areas have different lengths.".into());
        }
        let mut ata = vec![0.0; NTERMS * NTERMS];
        let mut atb = vec![0.0; NTERMS];
        let mut basis = vec![0.0; NTERMS];
        let mut used = 0;
        for (node, (&sag, &weight)) in nodes_mm.iter().zip(sag_mm.iter().zip(area.iter())) {
            if !(weight > 0.0 && sag.is_finite()) {
                continue;
            }
            let rho = node[0].hypot(node[1]) / radius_mm;
            if !(rho.is_finite() && rho <= 1.001) {
                continue;
            }
            fill_basis(rho.min(1.0), node[1].atan2(node[0]), &mut basis);
            for i in 0..NTERMS {
                atb[i] += weight * basis[i] * sag;
                for j in 0..NTERMS {
                    ata[i * NTERMS + j] += weight * basis[i] * basis[j];
                }
            }
            used += 1;
        }
        if used < NTERMS {
            return Err("The mesh has too few nodes to fit the primary figure.".into());
        }
        if !solve_linear(&mut ata, &mut atb, NTERMS) {
            return Err("The Zernike fit of the cell sag is singular.".into());
        }
        let coeff = atb;
        let mut acc = 0.0;
        let mut wsum = 0.0;
        for (node, (&sag, &weight)) in nodes_mm.iter().zip(sag_mm.iter().zip(area.iter())) {
            if !(weight > 0.0 && sag.is_finite()) {
                continue;
            }
            let rho = node[0].hypot(node[1]) / radius_mm;
            if !(rho.is_finite() && rho <= 1.001) {
                continue;
            }
            fill_basis(rho.min(1.0), node[1].atan2(node[0]), &mut basis);
            let predicted: f64 = basis.iter().zip(&coeff).map(|(b, c)| b * c).sum();
            let err = predicted - sag;
            acc += weight * err * err;
            wsum += weight;
        }
        let fit_residual_nm = if wsum > 0.0 {
            (acc / wsum).sqrt() * 1.0e6
        } else {
            0.0
        };
        Ok(Self {
            radius_mm,
            coeff,
            rms_nm,
            pv_nm,
            rms_refocus_nm,
            pv_refocus_nm,
            fit_residual_nm,
        })
    }

    /// Height in millimetres and its slopes ∂z/∂x, ∂z/∂y.
    pub fn sample(&self, x_mm: f64, y_mm: f64) -> (f64, f64, f64) {
        let radius = self.radius_mm;
        if !(radius > 0.0) {
            return (0.0, 0.0, 0.0);
        }
        let r = x_mm.hypot(y_mm);
        if r < 1e-9 {
            return self.sample_centre();
        }
        let rho = (r / radius).min(1.25);
        let theta = y_mm.atan2(x_mm);
        let drho_dx = x_mm / (r * radius);
        let drho_dy = y_mm / (r * radius);
        let dth_dx = -y_mm / (r * r);
        let dth_dy = x_mm / (r * r);
        let mut z = 0.0;
        let mut dz_drho = 0.0;
        let mut dz_dth = 0.0;
        for n in 0..=N_MAX {
            for m in (-(n as i32)..=n as i32).step_by(2) {
                let c = self.coeff[index(n, m)];
                if c == 0.0 {
                    continue;
                }
                let (radial, dradial) = radial(n, m.unsigned_abs(), rho);
                let scale = norm(n, m);
                let (ang, dang) = angular(m, theta);
                z += c * scale * radial * ang;
                dz_drho += c * scale * dradial * ang;
                dz_dth += c * scale * radial * dang;
            }
        }
        let dx = dz_drho * drho_dx + dz_dth * dth_dx;
        let dy = dz_drho * drho_dy + dz_dth * dth_dy;
        (z, dx, dy)
    }

    /// Height in millimetres after piston, tilt and defocus are removed.
    pub fn residual_mm(&self, x_mm: f64, y_mm: f64) -> f64 {
        let (z, _, _) = self.sample(x_mm, y_mm);
        let radius = self.radius_mm;
        if !(radius > 0.0) {
            return 0.0;
        }
        let r = x_mm.hypot(y_mm);
        let rho = (r / radius).min(1.25);
        let theta = if r < 1e-9 { 0.0 } else { y_mm.atan2(x_mm) };
        let mut removed = 0.0;
        for (n, m) in [(0, 0), (1, -1), (1, 1), (2, 0)] {
            let c = self.coeff[index(n, m)];
            if c == 0.0 {
                continue;
            }
            let (radial, _) = radial(n, m.unsigned_abs(), rho);
            let (ang, _) = angular(m, theta);
            removed += c * norm(n, m) * radial * ang;
        }
        z - removed
    }

    fn sample_centre(&self) -> (f64, f64, f64) {
        let radius = self.radius_mm;
        let mut z = 0.0;
        let mut dx = 0.0;
        let mut dy = 0.0;
        for n in 0..=N_MAX {
            for m in (-(n as i32)..=n as i32).step_by(2) {
                let c = self.coeff[index(n, m)];
                if c == 0.0 {
                    continue;
                }
                if m == 0 {
                    let (value, _) = radial(n, 0, 0.0);
                    z += c * norm(n, 0) * value;
                } else if n == 1 && m == 1 {
                    dx += c * norm(1, 1) / radius;
                } else if n == 1 && m == -1 {
                    dy += c * norm(1, -1) / radius;
                }
            }
        }
        (z, dx, dy)
    }
}

fn index(n: u32, m: i32) -> usize {
    (n * (n + 1) / 2 + ((n as i32 + m) / 2) as u32) as usize
}

fn norm(n: u32, m: i32) -> f64 {
    if m == 0 {
        (n as f64 + 1.0).sqrt()
    } else {
        (2.0 * (n as f64 + 1.0)).sqrt()
    }
}

/// Value and ∂/∂θ of the angular factor.
fn angular(m: i32, theta: f64) -> (f64, f64) {
    if m == 0 {
        (1.0, 0.0)
    } else if m > 0 {
        let (s, c) = (m as f64 * theta).sin_cos();
        (c, -(m as f64) * s)
    } else {
        let k = -m as f64;
        let (s, c) = (k * theta).sin_cos();
        (s, k * c)
    }
}

/// Radial polynomial Rₙᵐ and ∂R/∂ρ.
fn radial(n: u32, m: u32, rho: f64) -> (f64, f64) {
    let mut value = 0.0;
    let mut deriv = 0.0;
    let mut s = 0u32;
    let s_max = (n - m) / 2;
    while s <= s_max {
        let power = n - 2 * s;
        let sign = if s % 2 == 0 { 1.0 } else { -1.0 };
        let c = sign * FACT[(n - s) as usize]
            / (FACT[s as usize]
                * FACT[((n + m) / 2 - s) as usize]
                * FACT[((n - m) / 2 - s) as usize]);
        if power == 0 {
            value += c;
        } else {
            let rp = rho.powi(power as i32);
            value += c * rp;
            deriv += c * power as f64 * rho.powi(power as i32 - 1);
        }
        s += 1;
    }
    (value, deriv)
}

fn fill_basis(rho: f64, theta: f64, out: &mut [f64]) {
    for n in 0..=N_MAX {
        for m in (-(n as i32)..=n as i32).step_by(2) {
            let (radial, _) = radial(n, m.unsigned_abs(), rho);
            let (ang, _) = angular(m, theta);
            out[index(n, m)] = norm(n, m) * radial * ang;
        }
    }
}

fn solve_linear(a: &mut [f64], b: &mut [f64], n: usize) -> bool {
    for k in 0..n {
        let mut pivot = k;
        let mut best = a[k * n + k].abs();
        for i in (k + 1)..n {
            let v = a[i * n + k].abs();
            if v > best {
                best = v;
                pivot = i;
            }
        }
        if best < 1e-18 {
            return false;
        }
        if pivot != k {
            for j in k..n {
                a.swap(k * n + j, pivot * n + j);
            }
            b.swap(k, pivot);
        }
        let diag = a[k * n + k];
        for i in (k + 1)..n {
            let factor = a[i * n + k] / diag;
            a[i * n + k] = 0.0;
            for j in (k + 1)..n {
                a[i * n + j] -= factor * a[k * n + j];
            }
            b[i] -= factor * b[k];
        }
    }
    for i in (0..n).rev() {
        let mut sum = b[i];
        for j in (i + 1)..n {
            sum -= a[i * n + j] * b[j];
        }
        let value = sum / a[i * n + i];
        if !value.is_finite() {
            return false;
        }
        b[i] = value;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilt_slope_is_constant_and_defocus_is_quadratic() {
        let radius = 100.0;
        let tilt = PrimaryFigure::from_coefficients(radius, vec![0.0, 0.0, 1.0]);
        let (z, dx, dy) = tilt.sample(25.0, 0.0);
        assert!((z - 0.5).abs() < 1e-12, "{z}");
        assert!((dx - 0.02).abs() < 1e-12, "{dx}");
        assert!(dy.abs() < 1e-12, "{dy}");
        let (z0, dx0, dy0) = tilt.sample(0.0, 0.0);
        assert!(z0.abs() < 1e-12 && (dx0 - 0.02).abs() < 1e-12 && dy0.abs() < 1e-12);

        let mut coeff = vec![0.0; NTERMS];
        coeff[4] = 1.0;
        let focus = PrimaryFigure::from_coefficients(radius, coeff);
        let (centre, _, _) = focus.sample(0.0, 0.0);
        let (edge, _, _) = focus.sample(radius, 0.0);
        // √3 (2ρ² − 1) is −√3 at the centre and +√3 at the edge.
        assert!((centre + 3.0_f64.sqrt()).abs() < 1e-12, "{centre}");
        assert!((edge - 3.0_f64.sqrt()).abs() < 1e-12, "{edge}");
    }

    #[test]
    fn a_fitted_figure_reproduces_its_polynomials() {
        let radius = 80.0;
        let mut coeff = vec![0.0; NTERMS];
        coeff[4] = 2.0e-3;
        coeff[5] = -1.0e-3;
        coeff[9] = 4.0e-4;
        let original = PrimaryFigure::from_coefficients(radius, coeff.clone());
        let mut nodes = Vec::new();
        let mut sag = Vec::new();
        for i in 0..12 {
            for j in 0..24 {
                let rho = i as f64 / 11.0;
                let theta = j as f64 * std::f64::consts::TAU / 24.0;
                let x = radius * rho * theta.cos();
                let y = radius * rho * theta.sin();
                nodes.push([x, y]);
                sag.push(original.sample(x, y).0);
            }
        }
        let area = vec![1.0; nodes.len()];
        let fitted = PrimaryFigure::fit(radius, &nodes, &area, &sag, 0.0, 0.0, 0.0, 0.0).unwrap();
        for (i, expected) in coeff.iter().enumerate() {
            assert!(
                (fitted.coeff[i] - expected).abs() < 1e-8,
                "term {i}: {} vs {expected}",
                fitted.coeff[i]
            );
        }
        assert!(fitted.fit_residual_nm < 1e-3, "{}", fitted.fit_residual_nm);
    }
}
