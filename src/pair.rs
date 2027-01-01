//! 実験 KM（12/29、cargo の機能 pair_a・pair_b。baseline/pair_20261229/PLAN.md）：駒どうしの利きの関係を、ネットの入力に足す。
//!
//! どちらも「視点ごとに盤を回し、自分の駒か相手の駒かを分ける」のは今までの入力と同じ。玉は受け手にしない。
//!   案A（pair_a）「当たっている駒」：相手の利きがある駒1枚について
//!       受け手（持ち主 2 × 種類 9）× 升 81 × いちばん安い攻め駒の種類 10 × 味方の守りがあるか 2 ＝ 29,160
//!   案B（pair_b）「利きの組すべて」：利いている駒1枚と利かれている駒1枚の組について（当たりも、ひもも）
//!       攻め手（持ち主 2 × 種類 10）× 受け手（持ち主 2 × 種類 9）× 受け手の升 81 ＝ 29,160
//!       同じ種類の駒が2枚同じ駒に利いていれば、同じ番号が2回立つ（2回足す）
//! 駒の種類は、動きが同じ と金・成香・成桂・成銀 を金にまとめて 10 に分ける。番号はだいたい安い順。

use crate::bb::{ray_attack, ALL, BB};
use crate::position::Position;
use crate::types::*;

/// 入力の種類の数（案A も案B も同じ）
pub const N_PAIR: usize = 29_160;
/// 1つの局面で立つ数の上限。案A は玉以外の駒の数（38）まで。案B は、駒1枚が利く駒の数の上限の合計
/// （玉・竜・馬 6枚 × 8 ＋ 金・銀・桂・香・歩 34枚 × 6（全部が金の動きになったとき）＝ 252）より大きい 256
pub const MAX_A: usize = 40;
pub const MAX_B: usize = 256;

/// 駒種 → 種類の番号：歩0 香1 桂2 銀3 金4（と金・成香・成桂・成銀も） 角5 飛6 馬7 竜8 玉9
pub const KIND: [u8; 15] = [255, 0, 1, 2, 3, 5, 6, 4, 9, 4, 4, 4, 4, 7, 8];

/// 案A の番号。rel_c は視点から見た受け手の持ち主（自分 0・相手 1）、rs は視点から見た升
#[inline(always)]
fn id_a(rel_c: usize, k: usize, rs: usize, cheapest: usize, guarded: usize) -> usize {
    (rel_c * 9 + k) * (81 * 20) + rs * 20 + cheapest * 2 + guarded
}

/// 案B の番号
#[inline(always)]
fn id_b(att_rel: usize, att_k: usize, vic_rel: usize, vic_k: usize, rs: usize) -> usize {
    (att_rel * 10 + att_k) * (18 * 81) + (vic_rel * 9 + vic_k) * 81 + rs
}

/// 左右反転した升
#[inline]
fn mirror_sq(s: usize) -> usize {
    (8 - s / 9) * 9 + s % 9
}

/// 左右反転した入力の番号（案A）
pub fn mirror_a(f: usize) -> usize {
    let (cls, r) = (f / (81 * 20), f % (81 * 20));
    cls * (81 * 20) + mirror_sq(r / 20) * 20 + r % 20
}

/// 左右反転した入力の番号（案B）
pub fn mirror_b(f: usize) -> usize {
    f / 81 * 81 + mirror_sq(f % 81)
}

/// 段 r（0〜8）の9升
const fn rank(r: usize) -> u128 {
    let mut t = 0u128;
    let mut f = 0;
    while f < 9 {
        t |= 1u128 << (f * 9 + r);
        f += 1;
    }
    t
}
const R0: u128 = rank(0);
const R8: u128 = rank(8);

/// 印を1升ずらす：段を減らす・増やす、筋を減らす・増やす（盤の外へ出る分は消える）
#[inline(always)]
fn up(x: u128) -> u128 { (x & !R0) >> 1 }
#[inline(always)]
fn down(x: u128) -> u128 { (x & !R8) << 1 }
#[inline(always)]
fn lo_file(x: u128) -> u128 { x >> 9 }
#[inline(always)]
fn hi_file(x: u128) -> u128 { (x << 9) & ALL }
/// 手番 c から見て前へ1升
#[inline(always)]
fn fwd(c: usize, x: u128) -> u128 { if c == BLACK { up(x) } else { down(x) } }

#[inline(always)]
fn bishop_rays(occ: u128, s: usize) -> u128 {
    ray_attack(occ, 1, s) | ray_attack(occ, 2, s) | ray_attack(occ, 5, s) | ray_attack(occ, 6, s)
}
#[inline(always)]
fn rook_rays(occ: u128, s: usize) -> u128 {
    ray_attack(occ, 0, s) | ray_attack(occ, 3, s) | ray_attack(occ, 4, s) | ray_attack(occ, 7, s)
}
/// 手番 c の香の走る方向（bb の ray の番号。先手は 0＝段が減る向き、後手は 7）
#[inline(always)]
fn lance_dir(c: usize) -> usize { if c == BLACK { 0 } else { 7 } }

/// 手番 c の、駒の種類ごとの利き（同じ種類の駒の利きは1つにまとめる）
#[inline]
fn attacks_by_kind(pos: &Position, c: usize) -> [u128; 10] {
    let b = &pos.bb[c];
    let occ = pos.occ;
    let mut a = [0u128; 10];
    a[0] = fwd(c, b[PAWN as usize]);
    let mut t = b[LANCE as usize];
    while t != 0 {
        let s = t.trailing_zeros() as usize;
        t &= t - 1;
        a[1] |= ray_attack(occ, lance_dir(c), s);
    }
    let kn = fwd(c, fwd(c, b[KNIGHT as usize]));
    a[2] = lo_file(kn) | hi_file(kn);
    let si = b[SILVER as usize];
    let side = lo_file(si) | hi_file(si);
    a[3] = fwd(c, si | side) | fwd(c ^ 1, side);
    let go = b[GOLD as usize] | b[PRO_PAWN as usize] | b[PRO_LANCE as usize] | b[PRO_KNIGHT as usize] | b[PRO_SILVER as usize];
    let side = lo_file(go) | hi_file(go);
    a[4] = fwd(c, go | side) | side | fwd(c ^ 1, go);
    let mut t = b[BISHOP as usize];
    while t != 0 {
        a[5] |= bishop_rays(occ, t.trailing_zeros() as usize);
        t &= t - 1;
    }
    let mut t = b[ROOK as usize];
    while t != 0 {
        a[6] |= rook_rays(occ, t.trailing_zeros() as usize);
        t &= t - 1;
    }
    let ho = b[HORSE as usize];
    let mut t = ho;
    while t != 0 {
        a[7] |= bishop_rays(occ, t.trailing_zeros() as usize);
        t &= t - 1;
    }
    a[7] |= up(ho) | down(ho) | lo_file(ho) | hi_file(ho);
    let dr = b[DRAGON as usize];
    let mut t = dr;
    while t != 0 {
        a[8] |= rook_rays(occ, t.trailing_zeros() as usize);
        t &= t - 1;
    }
    let ud = up(dr) | down(dr);
    a[8] |= lo_file(ud) | hi_file(ud);
    let ki = b[KING as usize];
    let row = ki | lo_file(ki) | hi_file(ki);
    a[9] = (row | up(row) | down(row)) & !ki;
    a
}

/// 案A の入力を out[視点] に書き、数を返す（どちらの視点も同じ数。並びの順番も同じ駒の順）
#[inline]
pub fn fill_a<const N: usize>(pos: &Position, out: &mut [[u16; N]; 2]) -> usize {
    let at = [attacks_by_kind(pos, BLACK), attacks_by_kind(pos, WHITE)];
    let all = [at[0].iter().fold(0, |x, y| x | y), at[1].iter().fold(0, |x, y| x | y)];
    let mut n = 0;
    for c in 0..2 {
        let own = pos.bb[c].iter().fold(0u128, |x, y| x | y) & !pos.bb[c][KING as usize];
        // 相手の利きがある自分の駒。安い攻め駒の種類から順に決めていく
        let mut rest = own & all[c ^ 1];
        for (m, &a) in at[c ^ 1].iter().enumerate() {
            let mut t = a & rest;
            rest &= !t;
            while t != 0 {
                let s = t.trailing_zeros() as usize;
                t &= t - 1;
                let k = KIND[type_of(pos.board[s]) as usize] as usize;
                let g = ((all[c] >> s) & 1) as usize;
                out[BLACK][n] = id_a(c, k, s, m, g) as u16;
                out[WHITE][n] = id_a(c ^ 1, k, 80 - s, m, g) as u16;
                n += 1;
            }
        }
    }
    n
}

/// 案B の、視点ごとの番号の部品。攻め手の駒（盤の駒の番号 0〜31）→ 番号の頭、受け手の駒 → 番号の途中
const ATT_BASE: [[u16; 32]; 2] = build_base(true);
const VIC_BASE: [[u16; 32]; 2] = build_base(false);
const fn build_base(att: bool) -> [[u16; 32]; 2] {
    let mut t = [[0u16; 32]; 2];
    let mut persp = 0;
    while persp < 2 {
        let mut c = 0;
        while c < 2 {
            let mut pt = 1;
            while pt < 15 {
                let rel = if c != persp { 1 } else { 0 };
                let k = KIND[pt] as usize;
                t[persp][pt | (c << 4)] = if att {
                    ((rel * 10 + k) * (18 * 81)) as u16
                } else if k < 9 {
                    ((rel * 9 + k) * 81) as u16
                } else {
                    0
                };
                pt += 1;
            }
            c += 1;
        }
        persp += 1;
    }
    t
}

/// 案B の入力を out[視点] に書き、数を返す
#[inline]
pub fn fill_b<const N: usize>(pos: &Position, out: &mut [[u16; N]; 2]) -> usize {
    let occ = pos.occ;
    let kings = pos.bb[BLACK][KING as usize] | pos.bb[WHITE][KING as usize];
    let vict = occ & !kings;
    let mut n = 0;
    let mut pieces = occ;
    while pieces != 0 {
        let s = pieces.trailing_zeros() as usize;
        pieces &= pieces - 1;
        let p = pos.board[s];
        let (c, pt) = (color_of(p), type_of(p));
        let mut a = BB.step_att[c][pt as usize][s];
        match pt {
            LANCE => a |= ray_attack(occ, lance_dir(c), s),
            BISHOP | HORSE => a |= bishop_rays(occ, s),
            ROOK | DRAGON => a |= rook_rays(occ, s),
            _ => {}
        }
        let mut t = a & vict;
        let (ab, aw) = (ATT_BASE[BLACK][p as usize & 31], ATT_BASE[WHITE][p as usize & 31]);
        while t != 0 {
            let v = t.trailing_zeros() as usize;
            t &= t - 1;
            let q = pos.board[v] as usize & 31;
            out[BLACK][n] = ab + VIC_BASE[BLACK][q] + v as u16;
            out[WHITE][n] = aw + VIC_BASE[WHITE][q] + (80 - v) as u16;
            n += 1;
        }
    }
    n
}

/// 点検用：盤の配列だけを見て、1升ずつ単純に数える計算。ビットの表も、上の番号の部品も使わない。
/// 戻り値は [案A, 案B] の、視点 persp の番号の一覧（並びは升の順。比べるときは並べ替える）
pub fn slow(board: &[u8; 81], persp: usize) -> [Vec<u32>; 2] {
    // 先手から見た（筋の増分, 段の増分）。段が減る向きが前
    const N: (i32, i32) = (0, -1);
    const S: (i32, i32) = (0, 1);
    const E: (i32, i32) = (-1, 0);
    const W: (i32, i32) = (1, 0);
    const NE: (i32, i32) = (-1, -1);
    const NW: (i32, i32) = (1, -1);
    const SE: (i32, i32) = (-1, 1);
    const SW: (i32, i32) = (1, 1);
    let step = |pt: u8| -> Vec<(i32, i32)> {
        match pt {
            PAWN => vec![N],
            KNIGHT => vec![(-1, -2), (1, -2)],
            SILVER => vec![N, NE, NW, SE, SW],
            GOLD | PRO_PAWN | PRO_LANCE | PRO_KNIGHT | PRO_SILVER => vec![N, NE, NW, E, W, S],
            KING => vec![N, S, E, W, NE, NW, SE, SW],
            HORSE => vec![N, S, E, W],
            DRAGON => vec![NE, NW, SE, SW],
            _ => vec![],
        }
    };
    let slide = |pt: u8| -> Vec<(i32, i32)> {
        match pt {
            LANCE => vec![N],
            BISHOP | HORSE => vec![NE, NW, SE, SW],
            ROOK | DRAGON => vec![N, S, E, W],
            _ => vec![],
        }
    };
    let kind = |pt: u8| -> usize {
        match pt {
            PAWN => 0,
            LANCE => 1,
            KNIGHT => 2,
            SILVER => 3,
            GOLD | PRO_PAWN | PRO_LANCE | PRO_KNIGHT | PRO_SILVER => 4,
            BISHOP => 5,
            ROOK => 6,
            HORSE => 7,
            DRAGON => 8,
            _ => 9,
        }
    };
    // att[升][手番]：その升の駒に利いている駒の種類の一覧
    let mut att: Vec<[Vec<usize>; 2]> = (0..81).map(|_| [vec![], vec![]]).collect();
    for s in 0..81usize {
        let p = board[s];
        if p == 0 { continue; }
        let (c, pt) = (color_of(p), type_of(p));
        let sg = if c == BLACK { 1 } else { -1 };
        let (f0, r0) = ((s / 9) as i32, (s % 9) as i32);
        let on = |f: i32, r: i32| (0..9).contains(&f) && (0..9).contains(&r);
        for (df, dr) in step(pt) {
            let (f, r) = (f0 + sg * df, r0 + sg * dr);
            if on(f, r) && board[(f * 9 + r) as usize] != 0 {
                att[(f * 9 + r) as usize][c].push(kind(pt));
            }
        }
        for (df, dr) in slide(pt) {
            let (mut f, mut r) = (f0 + sg * df, r0 + sg * dr);
            while on(f, r) {
                if board[(f * 9 + r) as usize] != 0 {
                    att[(f * 9 + r) as usize][c].push(kind(pt));
                    break;
                }
                f += sg * df;
                r += sg * dr;
            }
        }
    }
    let (mut a, mut b) = (vec![], vec![]);
    for s in 0..81usize {
        let p = board[s];
        if p == 0 || type_of(p) == KING { continue; }
        let (c, k) = (color_of(p), kind(type_of(p)));
        let rel = |x: usize| if x == persp { 0usize } else { 1 };
        let rs = if persp == BLACK { s } else { 80 - s };
        let (enemy, own) = (&att[s][c ^ 1], &att[s][c]);
        if let Some(&m) = enemy.iter().min() {
            let guarded = if own.is_empty() { 0 } else { 1 };
            // 受け手 → 升 → 攻め駒 → 守り の順に、混合基数で組み立てる
            a.push((((rel(c) * 9 + k) * 81 + rs) * 10 + m) as u32 * 2 + guarded);
        }
        for x in 0..2 {
            for &m in &att[s][x] {
                // 攻め手の持ち主 → 種類 → 受け手の持ち主 → 種類 → 升
                b.push(((((rel(x) * 10 + m) * 2 + rel(c)) * 9 + k) * 81 + rs) as u32);
            }
        }
    }
    [a, b]
}

#[cfg(all(test, feature = "v_bb"))]
mod tests {
    use super::*;

    fn sorted(v: &[u16]) -> Vec<u32> {
        let mut v: Vec<u32> = v.iter().map(|&x| x as u32).collect();
        v.sort_unstable();
        v
    }

    fn mirrored_board(b: &[u8; 81]) -> [u8; 81] {
        let mut o = [0u8; 81];
        for s in 0..81 { o[mirror_sq(s)] = b[s]; }
        o
    }

    /// 盤を180度回して、駒の持ち主を入れ替える
    fn swapped_board(b: &[u8; 81]) -> [u8; 81] {
        let mut o = [0u8; 81];
        for s in 0..81 { if b[s] != 0 { o[80 - s] = b[s] ^ 16; } }
        o
    }

    fn check(pos: &Position) -> (usize, usize) {
        let (mut fa, mut fb) = ([[0u16; MAX_A]; 2], [[0u16; MAX_B]; 2]);
        let (na, nb) = (fill_a(pos, &mut fa), fill_b(pos, &mut fb));
        for persp in 0..2 {
            let [mut sa, mut sb] = slow(&pos.board, persp);
            sa.sort_unstable();
            sb.sort_unstable();
            assert_eq!(sorted(&fa[persp][..na]), sa, "案A が単純な計算と合わない");
            assert_eq!(sorted(&fb[persp][..nb]), sb, "案B が単純な計算と合わない");
            assert!(sa.iter().chain(&sb).all(|&x| (x as usize) < N_PAIR));
            // 左右反転した盤の入力は、番号を反転したものと同じ
            let m = Position::from_parts(mirrored_board(&pos.board), pos.hand, pos.side);
            let (mut ma, mut mb) = ([[0u16; MAX_A]; 2], [[0u16; MAX_B]; 2]);
            assert_eq!((fill_a(&m, &mut ma), fill_b(&m, &mut mb)), (na, nb));
            let map = |v: &[u16], f: fn(usize) -> usize| { let mut o: Vec<u32> = v.iter().map(|&x| f(x as usize) as u32).collect(); o.sort_unstable(); o };
            assert_eq!(sorted(&ma[persp][..na]), map(&fa[persp][..na], mirror_a));
            assert_eq!(sorted(&mb[persp][..nb]), map(&fb[persp][..nb], mirror_b));
            // 先後を入れ替えた盤の、逆の視点の入力は同じ
            let w = Position::from_parts(swapped_board(&pos.board), [pos.hand[1], pos.hand[0]], pos.side ^ 1);
            assert_eq!((fill_a(&w, &mut ma), fill_b(&w, &mut mb)), (na, nb));
            assert_eq!(sorted(&ma[persp ^ 1][..na]), sa);
            assert_eq!(sorted(&mb[persp ^ 1][..nb]), sb);
        }
        (na, nb)
    }

    /// ランダムな対局の局面（成り駒・王手の局面も多く出る）で、速い計算と単純な計算が完全に一致する
    #[test]
    fn fast_matches_slow_on_random_games() {
        let mut rng = 20261229u64;
        let (mut na, mut nb, mut n) = (0, 0, 0);
        for _ in 0..60 {
            let mut pos = Position::startpos();
            for _ in 0..200 {
                let moves = pos.legal_moves();
                if moves.is_empty() { break; }
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                pos.do_move(moves[(rng % moves.len() as u64) as usize]);
                let (a, b) = check(&pos);
                na += a;
                nb += b;
                n += 1;
            }
        }
        assert!(n > 5000 && na > n && nb > 10 * n, "確かめた数が少ない: 局面 {} 案A {} 案B {}", n, na, nb);
    }

    /// 手で数えた小さな局面：先手 玉9i・金5e、後手 玉1a・銀5d・歩5c。
    /// 金は銀に当たり（銀は歩に守られていない。後手の歩5c は 5d の銀に利いている → 守りあり）、銀は金に当たり（守りなし）
    #[test]
    fn small_position_by_hand() {
        let sq = |file: usize, r: usize| (file - 1) * 9 + (r - 1);
        let mut b = [0u8; 81];
        b[sq(9, 9)] = make_piece(BLACK, KING);
        b[sq(5, 5)] = make_piece(BLACK, GOLD);
        b[sq(1, 1)] = make_piece(WHITE, KING);
        b[sq(5, 4)] = make_piece(WHITE, SILVER);
        b[sq(5, 3)] = make_piece(WHITE, PAWN);
        let pos = Position::from_parts(b, [[0; 8]; 2], BLACK);
        assert_eq!(check(&pos), (2, 3));
        let mut f = [[0u16; MAX_A]; 2];
        fill_a(&pos, &mut f);
        // 先手の視点：自分の金（種類4）が 5e で銀（3）に当たり・守りなし、相手の銀（9+3）が 5d で金（4）に当たり・守りあり
        let mut want = vec![(4 * 81 + sq(5, 5) as u32) * 20 + 3 * 2, (12 * 81 + sq(5, 4) as u32) * 20 + 4 * 2 + 1];
        want.sort_unstable();
        assert_eq!(sorted(&f[BLACK][..2]), want);
    }

    /// 左右反転は2回で元に戻り、番号の範囲を出ない
    #[test]
    fn mirrors_are_involutions() {
        for f in 0..N_PAIR {
            for m in [mirror_a, mirror_b] {
                assert!(m(f) < N_PAIR);
                assert_eq!(m(m(f)), f);
            }
        }
    }
}
