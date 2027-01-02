//! 実験 KM2 段0（baseline/pair2_20270102/PLAN.md）の点検。機能 v_pairinc を付けて組み立てる。
//! 使い方: pair_inc_check <局面.psv> <局面数> [スレッド数=8]　（ネットは埋め込みのもの）
//! 1. 足す入力の合計の範囲（±12・±16 を超える局面の数）
//! 2. 評価（合計を最後に1回だけ切る）が、差分にする前の計算（1行足すたびに切る）と違う局面の数と、そのうち途中で上限に当たった局面の数
//! 3. 局面ごとに1手（3回に1回は取る手）を無作為に指し、差分の合計が最初から求めた合計と一致するか

#[cfg(not(feature = "v_pairinc"))]
fn main() {
    eprintln!("機能 v_pairinc を付けて組み立ててください");
    std::process::exit(2);
}

#[cfg(feature = "v_pairinc")]
fn main() {
    use sailfish2::nn::{self, Acc};
    use sailfish2::psv::{decode, RECORD_BYTES};
    use sailfish2::types::*;
    use std::io::Read;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let n: usize = args[1].parse().expect("局面数");
    let threads: usize = args.get(2).map_or(8, |s| s.parse().expect("スレッド数"));
    let mut buf = vec![0u8; n * RECORD_BYTES];
    std::fs::File::open(&args[0]).expect("局面を読めません").read_exact(&mut buf).expect("局面が足りません");
    nn::load_default().expect("埋め込みのネットを読めません");
    let mut net = (*nn::global().expect("ネットがありません")).clone();
    net.set_quant(true);
    let net = std::sync::Arc::new(net);

    #[derive(Default, Clone, Copy)]
    struct R { n: usize, min: i32, max: i32, over12: usize, over16: usize, sat: usize, differ: usize, differ_unsat: usize, max_cp: f32, raw: usize, near: i32, ctl: usize, moved: usize, caps: usize, bad: usize }
    let per = n.div_ceil(threads) * RECORD_BYTES;
    let parts: Vec<R> = std::thread::scope(|sc| {
        let hs: Vec<_> = buf.chunks(per).enumerate().map(|(t, part)| {
            let net = net.clone();
            sc.spawn(move || {
                let mut r = R { near: i32::MIN, ..R::default() };
                let mut s = 0x9e37_79b9_7f4a_7c15u64 ^ (t as u64 + 1);
                let mut rnd = move || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; s };
                let (mut acc, mut next, mut fresh) = (Acc::default(), Acc::default(), Acc::default());
                for rec in part.chunks_exact(RECORD_BYTES) {
                    let mut pos = decode(rec).expect("局面の形が不正").pos;
                    net.refresh(&pos, &mut acc);
                    let (lo, hi) = (*acc.p.iter().flatten().min().unwrap(), *acc.p.iter().flatten().max().unwrap());
                    r.n += 1;
                    r.min = r.min.min(lo);
                    r.max = r.max.max(hi);
                    let big = hi.max(-lo);
                    r.over12 += (big > 12 * nn::Q_S1) as usize;
                    r.over16 += (big > i16::MAX as i32) as usize;
                    let sat = net.pair_saturates(&acc, &pos);
                    r.sat += sat as usize;
                    let (a, b) = (net.forward_raw_pos(&acc, &pos), net.forward_raw_pos_full(&acc, &pos));
                    if a.to_bits() != b.to_bits() {
                        r.differ += 1;
                        r.differ_unsat += !sat as usize;
                        r.max_cp = r.max_cp.max((a - b).abs() * nn::OUT_SCALE);
                    }
                    // 空回りしていないかの確かめ：活性化に入れる前の値が違う局面と、そのうち 0 にいちばん近い値
                    let mut any = false;
                    for (x, y) in net.pair_both(&acc, &pos) {
                        if x != y {
                            any = true;
                            let m = x.max(y); // どちらも 0 以下なら、活性化のあとはどちらも 0
                            r.near = r.near.max(if m <= 0 { m - (1 << 20) } else { m });
                        }
                    }
                    r.raw += any as usize;
                    // わざと合計を 0 にすると評価が変わるか
                    let keep = acc.p;
                    acc.p = [[0; nn::PW]; 2];
                    r.ctl += (net.forward_raw_pos(&acc, &pos).to_bits() != b.to_bits()) as usize;
                    acc.p = keep;
                    let moves = pos.legal_moves();
                    if moves.is_empty() { continue; }
                    let takes: Vec<Move> = moves.iter().copied().filter(|&m| !mv_is_drop(m) && pos.board[mv_to(m)] != 0).collect();
                    let list = if rnd() % 3 == 0 && !takes.is_empty() { &takes } else { &moves };
                    let m = list[(rnd() % list.len() as u64) as usize];
                    let cap = if mv_is_drop(m) { 0 } else { pos.board[mv_to(m)] };
                    pos.do_move(m);
                    net.apply_after(&acc, &pos, m, cap, &mut next);
                    net.refresh(&pos, &mut fresh);
                    r.moved += 1;
                    r.caps += (cap != 0) as usize;
                    r.bad += (next.p != fresh.p) as usize;
                }
                r
            })
        }).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut r = R { near: i32::MIN, ..R::default() };
    for p in &parts {
        r.n += p.n; r.min = r.min.min(p.min); r.max = r.max.max(p.max); r.over12 += p.over12; r.over16 += p.over16; r.sat += p.sat;
        r.differ += p.differ; r.differ_unsat += p.differ_unsat; r.max_cp = r.max_cp.max(p.max_cp); r.raw += p.raw; r.near = r.near.max(p.near); r.ctl += p.ctl; r.moved += p.moved; r.caps += p.caps; r.bad += p.bad;
    }
    let s1 = nn::Q_S1 as f32;
    println!("局面 {}：合計の範囲 {:.2} 〜 {:.2}、±12 を超えた局面 {}、±16 を超えた局面 {}", r.n, r.min as f32 / s1, r.max as f32 / s1, r.over12, r.over16);
    println!("評価が差分にする前と違う局面 {}（最大 {:.2}cp）、うち途中で上限に当たっていない局面 {}。上限に当たった局面は全部で {}", r.differ, r.max_cp, r.differ_unsat, r.sat);
    let near = if r.near <= 0 { format!("全部で2つとも 0 以下（0 にいちばん近いもの {:.2}）", (r.near + (1 << 20)) as f32 / s1) } else { format!("0 より大きいものがある（最大 {:.2}）", r.near as f32 / s1) };
    println!("確かめ：活性化に入れる前の値が違う局面 {}、違った値は{}。合計をわざと 0 にすると評価が変わる局面 {}", r.raw, near, r.ctl);
    println!("指した手 {}（取る手 {}）：差分の合計が合わない {}", r.moved, r.caps, r.bad);
    std::process::exit(if r.bad == 0 && r.differ_unsat == 0 { 0 } else { 1 });
}
