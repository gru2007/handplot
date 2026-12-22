//! Deterministic randomness: the same seed always produces the same page.

#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut r = Rng(seed ^ 0x9E37_79B9_7F4A_7C15);
        r.next_u64();
        r
    }
    pub fn derive(&self, salt: u64) -> Rng {
        Rng::new(self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ salt.wrapping_mul(0x9E37_79B9))
    }
    pub fn next_u64(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// uniform [0,1)
    pub fn f(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// uniform [-1,1)
    pub fn s(&mut self) -> f64 {
        self.f() * 2.0 - 1.0
    }
    /// approx. normal(0,1)
    pub fn gauss(&mut self) -> f64 {
        let u1 = self.f().max(1e-12);
        let u2 = self.f();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }
    pub fn pick(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next_u64() % n as u64) as usize }
    }
}

/// Smooth 1-D value noise in [-1,1] (cosine interpolated lattice).
#[derive(Clone, Debug)]
pub struct Noise1 {
    vals: Vec<f64>,
}

impl Noise1 {
    pub fn new(rng: &mut Rng, n: usize) -> Noise1 {
        Noise1 { vals: (0..n.max(2)).map(|_| rng.s()).collect() }
    }
    pub fn at(&self, t: f64) -> f64 {
        let n = self.vals.len();
        let t = t.rem_euclid(n as f64);
        let i = t.floor() as usize % n;
        let j = (i + 1) % n;
        let f = t - t.floor();
        let w = (1.0 - (f * std::f64::consts::PI).cos()) * 0.5;
        self.vals[i] * (1.0 - w) + self.vals[j] * w
    }
}
