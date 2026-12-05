//! A small catalogue of Schott optical glasses with Sellmeier dispersion.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Glass {
    NBk7,
    NK5,
    NBak2,
    NSk16,
    NLak9,
    NF2,
    NSf2,
    NSf6,
}

impl Glass {
    pub const ALL: [Glass; 8] = [
        Glass::NBk7,
        Glass::NK5,
        Glass::NBak2,
        Glass::NSk16,
        Glass::NLak9,
        Glass::NF2,
        Glass::NSf2,
        Glass::NSf6,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Glass::NBk7 => "N-BK7",
            Glass::NK5 => "N-K5",
            Glass::NBak2 => "N-BAK2",
            Glass::NSk16 => "N-SK16",
            Glass::NLak9 => "N-LAK9",
            Glass::NF2 => "N-F2",
            Glass::NSf2 => "N-SF2",
            Glass::NSf6 => "N-SF6",
        }
    }

    /// Schott Sellmeier coefficients B1..B3 and C1..C3 (µm²).
    fn sellmeier(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Glass::NBk7 => (
                [1.03961212, 0.231792344, 1.01046945],
                [0.00600069867, 0.0200179144, 103.560653],
            ),
            Glass::NK5 => (
                [1.08511833, 0.199562005, 0.930511663],
                [0.00661099503, 0.024110866, 111.982777],
            ),
            Glass::NBak2 => (
                [1.01662154, 0.319903051, 0.937232995],
                [0.00592383763, 0.0203828415, 113.118417],
            ),
            Glass::NSk16 => (
                [1.34317774, 0.241144399, 0.994317969],
                [0.00704687339, 0.0229005, 92.7508526],
            ),
            Glass::NLak9 => (
                [1.46231905, 0.344399589, 1.15508372],
                [0.00724270156, 0.0243353131, 85.4686868],
            ),
            Glass::NF2 => (
                [1.39757037, 0.159201403, 1.2686543],
                [0.00995906143, 0.0546931752, 119.248346],
            ),
            Glass::NSf2 => (
                [1.47343127, 0.163681849, 1.36920899],
                [0.0109019098, 0.0585683687, 127.404933],
            ),
            Glass::NSf6 => (
                [1.77931763, 0.338149866, 2.08734474],
                [0.0133714182, 0.0617533621, 174.01759],
            ),
        }
    }

    /// Refractive index at `wavelength_nm`.
    pub fn index(self, wavelength_nm: f64) -> f64 {
        let l2 = (wavelength_nm * 1e-3).powi(2);
        let (b, c) = self.sellmeier();
        let sum: f64 = (0..3).map(|k| b[k] * l2 / (l2 - c[k])).sum();
        (1.0 + sum).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_matches_published_d_line_indices() {
        let nd = 587.5618;
        assert!((Glass::NBk7.index(nd) - 1.5168).abs() < 1e-4);
        assert!((Glass::NSf6.index(nd) - 1.80518).abs() < 1e-4);
        let published = [
            1.5168, 1.52249, 1.53996, 1.62041, 1.69100, 1.62005, 1.64769, 1.80518,
        ];
        for (glass, n) in Glass::ALL.into_iter().zip(published) {
            assert!(
                (glass.index(nd) - n).abs() < 2e-4,
                "{} {}",
                glass.name(),
                glass.index(nd)
            );
        }
        // Normal dispersion: blue bends more than red.
        for glass in Glass::ALL {
            assert!(glass.index(486.1) > glass.index(656.3));
        }
    }
}
