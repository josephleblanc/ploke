//! Vectors to index, made without a model.

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f32 {
        let (a, b) = (self.unit().max(1e-300), self.unit());
        ((-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()) as f32
    }
    fn gauss(&mut self, dim: usize) -> Vec<f32> {
        (0..dim).map(|_| self.normal()).collect()
    }
}

/// `mock_embedding` of `ploke-embed`, word for word.
fn mock(text: &str, dimensions: usize) -> Vec<f32> {
    let mut seed = 0xcbf29ce484222325_u64;
    for byte in text.as_bytes() {
        seed ^= u64::from(*byte);
        seed = seed.wrapping_mul(0x100000001b3);
    }
    (0..dimensions)
        .map(|idx| {
            seed ^= idx as u64;
            seed = seed.wrapping_mul(0x9e3779b97f4a7c15);
            let scaled = ((seed >> 40) as u32) as f32 / ((1_u32 << 24) as f32);
            (scaled * 2.0) - 1.0
        })
        .collect()
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= n);
}

/// `n` vectors and `q` queries of the same kind.
pub fn make(kind: &str, n: usize, q: usize, dim: usize) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let mut rng = Rng(7);
    let mut all: Vec<Vec<f32>> = match kind {
        "mock" => (0..n + q)
            .map(|i| mock(&format!("pub fn item_{i}() -> usize {{ {i} }}"), dim))
            .collect(),
        "same" => (0..n + q).map(|_| vec![0.5; dim]).collect(),
        // `cluster:<subspace>:<noise>`: a shared direction, a module of about 100 items, a type of about 10,
        // the item in a subspace, and a little noise in all dimensions.
        // `twins:<file>`: a line for each item with the number of its text. Equal texts have equal vectors.
        kind if kind.contains("twins:") => {
            let (like, file) = kind.split_once("twins:").unwrap();
            let like = if like.is_empty() {
                "cluster:24:0.25"
            } else {
                like
            };
            let text = std::fs::read_to_string(file).unwrap();
            let groups: Vec<usize> = text.lines().map(|l| l.parse().unwrap()).collect();
            assert_eq!(groups.len(), n, "one line for each item");
            let most = groups.iter().max().unwrap() + 1;
            let (texts, queries) = make(like, most, q, dim);
            groups
                .iter()
                .map(|g| texts[*g].clone())
                .chain(queries)
                .collect()
        }
        kind => {
            let mut parts = kind.split(':').skip(1).map(|p| p.parse::<f32>().unwrap());
            let sub = parts.next().unwrap_or(24.0) as usize;
            let noise = parts.next().unwrap_or(0.25);
            let basis: Vec<Vec<f32>> = (0..sub).map(|_| rng.gauss(dim)).collect();
            let shared = rng.gauss(dim);
            let point = |rng: &mut Rng| {
                let mut v = vec![0f32; dim];
                for b in &basis {
                    let w = rng.normal() / (sub as f32).sqrt();
                    v.iter_mut().zip(b).for_each(|(x, b)| *x += w * b);
                }
                v
            };
            let modules: Vec<_> = (0..(n / 100).max(1)).map(|_| point(&mut rng)).collect();
            let types: Vec<_> = (0..(n / 10).max(1))
                .map(|_| (rng.next() as usize % modules.len(), point(&mut rng)))
                .collect();
            (0..n + q)
                .map(|_| {
                    let (module, ty) = &types[rng.next() as usize % types.len()];
                    let (item, extra) = (point(&mut rng), rng.gauss(dim));
                    let mut v: Vec<f32> = (0..dim)
                        .map(|d| {
                            0.8 * shared[d]
                                + 0.6 * modules[*module][d]
                                + 0.6 * ty[d]
                                + 0.5 * item[d]
                                + noise * extra[d]
                        })
                        .collect();
                    normalize(&mut v);
                    v
                })
                .collect()
        }
    };
    let queries = all.split_off(n);
    (all, queries)
}

pub fn l2(a: &[f32], b: &[f32]) -> f64 {
    let (mut s, n) = ([0f32; 16], a.len() / 16 * 16);
    for (x, y) in a[..n].chunks_exact(16).zip(b[..n].chunks_exact(16)) {
        for i in 0..16 {
            s[i] += (x[i] - y[i]) * (x[i] - y[i]);
        }
    }
    let rest: f32 = a[n..]
        .iter()
        .zip(&b[n..])
        .map(|(x, y)| (x - y) * (x - y))
        .sum();
    (s.iter().sum::<f32>() + rest) as f64
}

pub fn nearest(all: &[Vec<f32>], q: &[f32], k: usize) -> Vec<(f64, usize)> {
    let mut d: Vec<_> = all.iter().enumerate().map(|(i, v)| (l2(v, q), i)).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    d.truncate(k);
    d
}

/// Local dimension (Levina and Bickel, 20 neighbours), nearest over mean distance, and how often the most
/// frequent neighbour is among the 20 nearest of another.
pub fn describe(name: &str, all: &[Vec<f32>]) {
    let k = 20.min(all.len() - 2);
    let mut hits = vec![0usize; all.len()];
    let (mut dim, mut ratio, mut counted) = (0.0, 0.0, 0.0);
    for v in all {
        let near = nearest(all, v, all.len());
        near[1..=k].iter().for_each(|(_, i)| hits[*i] += 1);
        let far = near[k].0.sqrt();
        if near[1].0 <= 1e-9 {
            continue;
        }
        let s: f64 = near[1..k].iter().map(|(d, _)| (far / d.sqrt()).ln()).sum();
        dim += s / (k as f64 - 1.0);
        ratio +=
            near[1].0.sqrt() / (near.iter().map(|n| n.0.sqrt()).sum::<f64>() / near.len() as f64);
        counted += 1.0;
    }
    println!(
        "{name:24} n {:6} | local dimension {:5.1} | nearest/mean {:.2} | most frequent neighbour {} (mean {k}), never one {:.0}%",
        all.len(),
        counted / dim,
        ratio / counted,
        hits.iter().max().unwrap(),
        100.0 * hits.iter().filter(|h| **h == 0).count() as f64 / all.len() as f64
    );
}
