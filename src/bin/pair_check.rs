//! 実験 KM（baseline/pair_20261229/PLAN.md の段0）の点検。
//! 使い方: pair_check <局面.psv> <局面数> [<ネット.nn> <出力.f32>]
//! 1. ビットの表で求めた入力の番号（案A・案B）が、盤を1升ずつ見る単純な計算と完全に一致するか。左右反転・先後の入れ替えでも合うか
//! 2. ネットを付けると、エンジンの計算（整数にする前）の評価値を f32 で書き出す（学習の道具の --dump-eval と比べる）。
//!    整数にしたネットとの差も表示する

use sailfish2::nn::*;
use sailfish2::pair::{self, MAX_A, MAX_B, N_PAIR};
use sailfish2::position::Position;
use sailfish2::psv::{decode, RECORD_BYTES};
use sailfish2::types::*;
use std::io::Read;

fn sorted(v: &[u16]) -> Vec<u32> {
    let mut v: Vec<u32> = v.iter().map(|&x| x as u32).collect();
    v.sort_unstable();
    v
}
fn mapped(v: &[u16], f: fn(usize) -> usize) -> Vec<u32> {
    let mut v: Vec<u32> = v.iter().map(|&x| f(x as usize) as u32).collect();
    v.sort_unstable();
    v
}

/// 速い計算（案A・案B）を視点ごとに並べ替えて返す
fn fast(pos: &Position) -> [[Vec<u32>; 2]; 2] {
    let (mut a, mut b) = ([[0u16; MAX_A]; 2], [[0u16; MAX_B]; 2]);
    let (na, nb) = (pair::fill_a(pos, &mut a), pair::fill_b(pos, &mut b));
    [0, 1].map(|p| [sorted(&a[p][..na]), sorted(&b[p][..nb])])
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 && args.len() != 4 {
        eprintln!("使い方: pair_check <局面.psv> <局面数> [<ネット.nn> <出力.f32>]");
        std::process::exit(2);
    }
    let n: usize = args[1].parse().expect("局面数");
    let mut buf = vec![0u8; n * RECORD_BYTES];
    std::fs::File::open(&args[0]).expect("局面を読めません").read_exact(&mut buf).expect("局面が足りません");
    let list: Vec<Position> = buf.chunks_exact(RECORD_BYTES).map(|r| decode(r).expect("局面の形が不正").pos).collect();

    let (mut na, mut nb, mut bad) = (0usize, 0usize, 0usize);
    let (mut max_a, mut max_b) = (0, 0);
    for (i, pos) in list.iter().enumerate() {
        let f = fast(pos);
        let mut ok = true;
        // 左右反転した盤と、180度回して持ち主を入れ替えた盤（どちらも盤の配列から作り直す）
        let (mut mb, mut sb) = ([0u8; 81], [0u8; 81]);
        for s in 0..81 {
            mb[(8 - s / 9) * 9 + s % 9] = pos.board[s];
            if pos.board[s] != 0 { sb[80 - s] = pos.board[s] ^ 16; }
        }
        let m = fast(&Position::from_parts(mb, pos.hand, pos.side));
        let w = fast(&Position::from_parts(sb, [pos.hand[1], pos.hand[0]], pos.side ^ 1));
        for p in 0..2 {
            let mut s = pair::slow(&pos.board, p);
            s[0].sort_unstable();
            s[1].sort_unstable();
            ok &= f[p] == s && s.iter().flatten().all(|&x| (x as usize) < N_PAIR);
            let back = |k: usize, g: fn(usize) -> usize| mapped(&m[p][k].iter().map(|&x| x as u16).collect::<Vec<_>>(), g);
            ok &= back(0, pair::mirror_a) == f[p][0] && back(1, pair::mirror_b) == f[p][1];
            ok &= w[p ^ 1] == f[p];
        }
        if !ok {
            if bad < 5 { println!("合わない局面 {}: {}", i, sailfish2::psv::sfen_key(pos, false)); }
            bad += 1;
        }
        na += f[0][0].len();
        nb += f[0][1].len();
        max_a = max_a.max(f[0][0].len());
        max_b = max_b.max(f[0][1].len());
    }
    println!("入力の番号：{} 局面のうち合わない {}  案A 平均 {:.3} 最大 {}  案B 平均 {:.3} 最大 {}", list.len(), bad,
        na as f64 / list.len() as f64, max_a, nb as f64 / list.len() as f64, max_b);

    if args.len() == 4 {
        let net = Network::from_bytes(&std::fs::read(&args[2]).expect("ネットを読めません")).expect("ネットの形が合いません");
        let mut q = net.clone();
        q.set_quant(true);
        let (mut a, mut b) = (Acc::default(), Acc::default());
        let mut out = Vec::with_capacity(n * 4);
        let (mut sum, mut worst) = (0f64, 0f32);
        for pos in &list {
            net.refresh(pos, &mut a);
            q.refresh(pos, &mut b);
            let base = if pos.side == BLACK { a.mat } else { -a.mat } as f32;
            assert!(!net.base_hc, "土台が駒割りだけのネットだけに使う");
            let e = net.forward_raw_pos(&a, pos) * OUT_SCALE;
            let d = (e - q.forward_raw_pos(&b, pos) * OUT_SCALE).abs();
            sum += d as f64;
            worst = worst.max(d);
            out.extend_from_slice(&(base + e).to_le_bytes());
        }
        std::fs::write(&args[3], &out).expect("出力できません");
        println!("評価値を {} に書いた。整数にしたネットとの差 平均 {:.3}cp 最大 {:.2}cp", args[3], sum / n as f64, worst);
    }
    if bad > 0 { std::process::exit(1); }
}
