//! 局面の表現・SFEN の読み込み・指し手生成・指し手の実行と取り消し。

use crate::types::*;

pub const START_SFEN: &str = "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1";
pub const NO_SQ: usize = 81;
pub const MAX_MOVES: usize = 1024;
/// Material swing when captured: removed board value plus the capturer's hand value.
pub const CAPTURE_VALUE: [i32; 15] = [
    0, 190, 655, 845, 1035, 1805, 2090, 1140, 20000,
    640, 880, 980, 1080, 1895, 2495,
];

/// 手を入れる配列。実験 速さ10 N（cargo の機能 v_nozero）では、作るときにゼロで埋めない
#[cfg(not(feature = "v_nozero"))]
type MoveBuf = [Move; MAX_MOVES];
#[cfg(feature = "v_nozero")]
pub use nozero::MoveBuf;

/// 実験 速さ10 N：ゼロで埋めない手の配列。書いた所（MoveList の len より前）だけを読む約束で使う
#[cfg(feature = "v_nozero")]
mod nozero {
    use super::{Move, MAX_MOVES};
    use std::mem::MaybeUninit;
    use std::ops::{Index, IndexMut, Range, RangeTo};

    pub struct MoveBuf([MaybeUninit<Move>; MAX_MOVES]);

    impl MoveBuf {
        #[inline(always)]
        pub fn new() -> Self {
            MoveBuf([const { MaybeUninit::uninit() }; MAX_MOVES])
        }
        #[inline(always)]
        pub fn put(&mut self, i: usize, m: Move) {
            self.0[i].write(m);
        }
        #[inline(always)]
        pub fn swap(&mut self, a: usize, b: usize) {
            self.0.swap(a, b);
        }
    }
    impl Index<usize> for MoveBuf {
        type Output = Move;
        #[inline(always)]
        fn index(&self, i: usize) -> &Move {
            // SAFETY: 呼ぶ側は、書き終えた添字（len より前）だけを読む
            unsafe { self.0[i].assume_init_ref() }
        }
    }
    impl IndexMut<usize> for MoveBuf {
        #[inline(always)]
        fn index_mut(&mut self, i: usize) -> &mut Move {
            // SAFETY: 整数を書き込むためだけに使う（読む前に必ず書く）
            unsafe { &mut *self.0[i].as_mut_ptr() }
        }
    }
    impl Index<Range<usize>> for MoveBuf {
        type Output = [Move];
        #[inline(always)]
        fn index(&self, r: Range<usize>) -> &[Move] {
            let s = &self.0[r];
            // SAFETY: MaybeUninit<Move> は Move と同じ並び。呼ぶ側は、書き終えた範囲だけを渡す
            unsafe { std::slice::from_raw_parts(s.as_ptr() as *const Move, s.len()) }
        }
    }
    impl Index<RangeTo<usize>> for MoveBuf {
        type Output = [Move];
        #[inline(always)]
        fn index(&self, r: RangeTo<usize>) -> &[Move] {
            &self[0..r.end]
        }
    }
}

pub struct MoveList {
    pub moves: MoveBuf,
    pub len: usize,
}

impl MoveList {
    pub fn new() -> Self {
        #[cfg(not(feature = "v_nozero"))]
        let moves = [0; MAX_MOVES];
        #[cfg(feature = "v_nozero")]
        let moves = MoveBuf::new();
        MoveList { moves, len: 0 }
    }
    #[inline]
    pub fn push(&mut self, m: Move) {
        #[cfg(not(feature = "v_nozero"))]
        { self.moves[self.len] = m; }
        #[cfg(feature = "v_nozero")]
        self.moves.put(self.len, m);
        self.len += 1;
    }
}

#[derive(Clone, Copy)]
struct StateInfo {
    mv: Move, // MOVE_NONE ならヌルムーブ
    captured: u8,
    key: u64, // 指す前の局面のハッシュ
    /// 実験 速さ6 V27（v_rep2）：この手（ヌルムーブ）の前の rep_floor（戻すときに使う。ヌルムーブ以外は 0）
    floor: u32,
}

#[derive(Clone)]
pub struct Position {
    pub board: [u8; 81],
    pub hand: [[u8; 8]; 2],
    pub side: usize,
    pub king: [usize; 2],
    pub key: u64,
    /// 実験 速さ4 V17（cargo の機能 v_bb）：手番・駒種ごとの駒のある升の印と、全部の駒の印（機能なしでは使わず、更新もしない）
    pub bb: [[u128; 15]; 2],
    pub occ: u128,
    history: Vec<StateInfo>,
    /// 実験 速さ6 V27（v_rep2）：history のうち、いちばん新しいヌルムーブの次の添字（無ければ 0）。千日手はここより前を調べない
    rep_floor: usize,
}

fn char_to_piece(ch: char) -> Option<(usize, u8)> {
    let c = if ch.is_ascii_uppercase() { BLACK } else { WHITE };
    let pt = match ch.to_ascii_uppercase() {
        'P' => PAWN,
        'L' => LANCE,
        'N' => KNIGHT,
        'S' => SILVER,
        'B' => BISHOP,
        'R' => ROOK,
        'G' => GOLD,
        'K' => KING,
        _ => return None,
    };
    Some((c, pt))
}

impl Position {
    pub fn startpos() -> Position {
        Position::from_sfen(START_SFEN).unwrap()
    }

    pub fn from_sfen(sfen: &str) -> Result<Position, String> {
        let parts: Vec<&str> = sfen.split_whitespace().collect();
        if parts.len() < 3 {
            return Err(format!("invalid sfen: {}", sfen));
        }
        let mut pos = Position {
            board: [0; 81],
            hand: [[0; 8]; 2],
            side: BLACK,
            king: [NO_SQ; 2],
            key: 0,
            bb: [[0; 15]; 2],
            occ: 0,
            history: Vec::with_capacity(1024),
            rep_floor: 0,
        };

        // 盤面: a段から i段へ、各段は 9筋から 1筋へ
        let mut rank = 0usize;
        let mut file: i32 = 8;
        let mut promo = false;
        for ch in parts[0].chars() {
            match ch {
                '/' => {
                    rank += 1;
                    file = 8;
                }
                '1'..='9' => file -= ch as i32 - '0' as i32,
                '+' => promo = true,
                _ => {
                    let (c, pt) = char_to_piece(ch).ok_or(format!("bad piece '{}'", ch))?;
                    let pt = if promo { pt + PROMOTE } else { pt };
                    promo = false;
                    if file < 0 || rank > 8 {
                        return Err("board overflow".into());
                    }
                    let sq = file as usize * 9 + rank;
                    pos.board[sq] = make_piece(c, pt);
                    if pt == KING {
                        pos.king[c] = sq;
                    }
                    file -= 1;
                }
            }
        }

        pos.side = match parts[1] {
            "b" => BLACK,
            "w" => WHITE,
            _ => return Err("bad side".into()),
        };

        if parts[2] != "-" {
            let mut n = 0u8;
            for ch in parts[2].chars() {
                if let Some(d) = ch.to_digit(10) {
                    n = n * 10 + d as u8;
                } else {
                    let (c, pt) = char_to_piece(ch).ok_or(format!("bad hand '{}'", ch))?;
                    pos.hand[c][pt as usize] += n.max(1);
                    n = 0;
                }
            }
        }

        pos.key = pos.compute_key();
        pos.rebuild_bb();
        Ok(pos)
    }

    /// 盤・持ち駒・手番から局面を作る（SFEN を経由しない。教師データの読み込み用）
    pub fn from_parts(board: [u8; 81], hand: [[u8; 8]; 2], side: usize) -> Position {
        let mut king = [NO_SQ; 2];
        for (sq, &p) in board.iter().enumerate() {
            if p != 0 && type_of(p) == KING { king[color_of(p)] = sq; }
        }
        let mut pos = Position { board, hand, side, king, key: 0, bb: [[0; 15]; 2], occ: 0, history: Vec::with_capacity(1024), rep_floor: 0 };
        pos.key = pos.compute_key();
        pos.rebuild_bb();
        pos
    }

    fn compute_key(&self) -> u64 {
        let mut k = 0u64;
        for sq in 0..81 {
            let p = self.board[sq];
            if p != 0 {
                k ^= ZOB.psq[p as usize][sq];
            }
        }
        for c in 0..2 {
            for pt in 1..8 {
                k ^= ZOB.hand[c][pt][self.hand[c][pt] as usize];
            }
        }
        if self.side == WHITE {
            k ^= ZOB.side;
        }
        k
    }

    /// 盤から印を作り直す（v_bb のとき）
    fn rebuild_bb(&mut self) {
        self.bb = [[0; 15]; 2];
        self.occ = 0;
        if cfg!(feature = "v_bb") {
            for sq in 0..81 {
                let p = self.board[sq];
                if p != 0 {
                    self.bb[color_of(p)][type_of(p) as usize] |= 1u128 << sq;
                    self.occ |= 1u128 << sq;
                }
            }
        }
    }

    /// 升 sq の駒を p にする（v_bb のときは印も直す）。盤を書き換えるときは必ずこれを使う
    #[inline(always)]
    fn set_sq(&mut self, sq: usize, p: u8) {
        if cfg!(feature = "v_bb") {
            let bit = 1u128 << sq;
            let old = self.board[sq];
            if old != 0 {
                self.bb[color_of(old)][type_of(old) as usize] ^= bit;
            }
            if p != 0 {
                self.bb[color_of(p)][type_of(p) as usize] ^= bit;
                self.occ |= bit;
            } else {
                self.occ &= !bit;
            }
        }
        self.board[sq] = p;
    }

    #[inline]
    fn add_hand(&mut self, c: usize, pt: u8, delta: i8) {
        let pt = pt as usize;
        let old = self.hand[c][pt];
        let new = (old as i8 + delta) as u8;
        self.key ^= ZOB.hand[c][pt][old as usize] ^ ZOB.hand[c][pt][new as usize];
        self.hand[c][pt] = new;
    }

    pub fn do_move(&mut self, m: Move) {
        let us = self.side;
        let to = mv_to(m);
        let mut st = StateInfo { mv: m, captured: 0, key: self.key, floor: 0 };
        if mv_is_drop(m) {
            let pt = mv_drop_pt(m);
            self.add_hand(us, pt, -1);
            let p = make_piece(us, pt);
            self.set_sq(to, p);
            self.key ^= ZOB.psq[p as usize][to];
        } else {
            let from = mv_from(m);
            let p = self.board[from];
            let cap = self.board[to];
            if cap != 0 {
                st.captured = cap;
                self.key ^= ZOB.psq[cap as usize][to];
                self.add_hand(us, unpromote(type_of(cap)), 1);
            }
            self.key ^= ZOB.psq[p as usize][from];
            self.set_sq(from, 0);
            let np = if mv_is_promo(m) { p + PROMOTE } else { p };
            self.set_sq(to, np);
            self.key ^= ZOB.psq[np as usize][to];
            if type_of(p) == KING {
                self.king[us] = to;
            }
        }
        self.history.push(st);
        self.side ^= 1;
        self.key ^= ZOB.side;
    }

    pub fn undo_move(&mut self) {
        let st = self.history.pop().expect("undo_move with empty history");
        self.side ^= 1;
        let us = self.side;
        let m = st.mv;
        let to = mv_to(m);
        if mv_is_drop(m) {
            self.set_sq(to, 0);
            self.hand[us][mv_drop_pt(m) as usize] += 1;
        } else {
            let from = mv_from(m);
            let p = self.board[to];
            let orig = if mv_is_promo(m) { p - PROMOTE } else { p };
            self.set_sq(from, orig);
            self.set_sq(to, st.captured);
            if st.captured != 0 {
                self.hand[us][unpromote(type_of(st.captured)) as usize] -= 1;
            }
            if type_of(orig) == KING {
                self.king[us] = from;
            }
        }
        self.key = st.key;
    }

    pub fn do_null(&mut self) {
        self.history.push(StateInfo { mv: MOVE_NONE, captured: 0, key: self.key, floor: self.rep_floor as u32 });
        self.rep_floor = self.history.len();
        self.side ^= 1;
        self.key ^= ZOB.side;
    }

    pub fn undo_null(&mut self) {
        let st = self.history.pop().unwrap();
        self.rep_floor = st.floor as usize;
        self.side ^= 1;
        self.key = st.key;
    }

    /// 升 sq に手番 by の駒が利いているか
    #[inline]
    pub fn attacked(&self, sq: usize, by: usize) -> bool {
        if cfg!(feature = "v_bb") { self.attacked_bb(sq, by) } else { self.attacked_slow(sq, by) }
    }

    /// 実験 速さ4 V17：`attacked_slow` と同じ判定を印で行う。1升の動きは表を引いて一度に、走る駒は線のいちばん近い駒だけを見る
    #[inline]
    fn attacked_bb(&self, sq: usize, by: usize) -> bool {
        Self::attacked_by_sets(&self.bb[by], self.occ, sq, by)
    }

    /// 実験 速さ8 X2：手番 by の駒種 pt の駒が升 s にあり、駒のある升が occ のとき、その駒が升 ksq に利くか（`attacked_by_sets` と同じ利き）
    #[inline(always)]
    fn piece_hits(by: usize, pt: u8, s: usize, occ: u128, ksq: usize) -> bool {
        use crate::bb::{first_on_ray, BB};
        let rs = &BB.rev_step[by];
        let on_ray = |dirs: &[usize]| dirs.iter().any(|&g| (BB.ray[g][ksq] >> s) & 1 != 0 && first_on_ray(occ, g, ksq) == Some(s));
        match pt {
            PAWN | KNIGHT | SILVER | GOLD | KING => (rs[pt as usize][ksq] >> s) & 1 != 0,
            PRO_PAWN | PRO_LANCE | PRO_KNIGHT | PRO_SILVER => (rs[GOLD as usize][ksq] >> s) & 1 != 0,
            LANCE => on_ray(&[if by == BLACK { 7 } else { 0 }]),
            ROOK => (BB.rook_reach[ksq] >> s) & 1 != 0 && on_ray(&[0, 3, 4, 7]),
            BISHOP => (BB.bishop_reach[ksq] >> s) & 1 != 0 && on_ray(&[1, 2, 5, 6]),
            DRAGON => (rs[DRAGON as usize][ksq] >> s) & 1 != 0 || ((BB.rook_reach[ksq] >> s) & 1 != 0 && on_ray(&[0, 3, 4, 7])),
            HORSE => (rs[HORSE as usize][ksq] >> s) & 1 != 0 || ((BB.bishop_reach[ksq] >> s) & 1 != 0 && on_ray(&[1, 2, 5, 6])),
            _ => false,
        }
    }

    /// 手番 by の駒の印が b、駒のある升が occ のとき、升 sq に利いているか
    #[inline(always)]
    fn attacked_by_sets(b: &[u128; 15], occ: u128, sq: usize, by: usize) -> bool {
        use crate::bb::{first_on_ray, BB};
        let rs = &BB.rev_step[by];
        let golds = b[GOLD as usize] | b[PRO_PAWN as usize] | b[PRO_LANCE as usize] | b[PRO_KNIGHT as usize] | b[PRO_SILVER as usize];
        let step = (rs[PAWN as usize][sq] & b[PAWN as usize])
            | (rs[KNIGHT as usize][sq] & b[KNIGHT as usize])
            | (rs[SILVER as usize][sq] & b[SILVER as usize])
            | (rs[GOLD as usize][sq] & golds)
            | (rs[KING as usize][sq] & b[KING as usize])
            | (rs[HORSE as usize][sq] & b[HORSE as usize])
            | (rs[DRAGON as usize][sq] & b[DRAGON as usize]);
        if step != 0 {
            return true;
        }
        let hit = |set: u128, g: usize| matches!(first_on_ray(occ, g, sq), Some(s) if (set >> s) & 1 != 0);
        let rooks = b[ROOK as usize] | b[DRAGON as usize];
        if rooks & BB.rook_reach[sq] != 0 && (hit(rooks, 0) || hit(rooks, 3) || hit(rooks, 4) || hit(rooks, 7)) {
            return true;
        }
        let bishops = b[BISHOP as usize] | b[HORSE as usize];
        if bishops & BB.bishop_reach[sq] != 0 && (hit(bishops, 1) || hit(bishops, 2) || hit(bishops, 5) || hit(bishops, 6)) {
            return true;
        }
        // 手番 by の香は、先手なら sq の下（方向 7）、後手なら上（方向 0）から利く
        let lances = b[LANCE as usize];
        let g = if by == BLACK { 7 } else { 0 };
        lances & BB.ray[g][sq] != 0 && hit(lances, g)
    }

    /// 実験 速さ4 V18：手番 by の駒のうち、駒のある升が occ（取り合いで消えた駒を除いたもの）のとき、升 sq に利いている駒の升
    fn attackers_bb(&self, sq: usize, by: usize, occ: u128) -> u128 {
        use crate::bb::{first_on_ray, BB};
        let b = &self.bb[by];
        let rs = &BB.rev_step[by];
        let m = |pt: u8| b[pt as usize] & occ;
        let golds = m(GOLD) | m(PRO_PAWN) | m(PRO_LANCE) | m(PRO_KNIGHT) | m(PRO_SILVER);
        let mut a = (rs[PAWN as usize][sq] & m(PAWN))
            | (rs[KNIGHT as usize][sq] & m(KNIGHT))
            | (rs[SILVER as usize][sq] & m(SILVER))
            | (rs[GOLD as usize][sq] & golds)
            | (rs[KING as usize][sq] & m(KING))
            | (rs[HORSE as usize][sq] & m(HORSE))
            | (rs[DRAGON as usize][sq] & m(DRAGON));
        let rooks = m(ROOK) | m(DRAGON);
        if rooks & BB.rook_reach[sq] != 0 {
            for g in [0, 3, 4, 7] {
                if let Some(s) = first_on_ray(occ, g, sq) {
                    a |= rooks & (1u128 << s);
                }
            }
        }
        let bishops = m(BISHOP) | m(HORSE);
        if bishops & BB.bishop_reach[sq] != 0 {
            for g in [1, 2, 5, 6] {
                if let Some(s) = first_on_ray(occ, g, sq) {
                    a |= bishops & (1u128 << s);
                }
            }
        }
        let lances = m(LANCE);
        let g = if by == BLACK { 7 } else { 0 };
        if lances & BB.ray[g][sq] != 0 {
            if let Some(s) = first_on_ray(occ, g, sq) {
                a |= lances & (1u128 << s);
            }
        }
        a
    }

    fn attacked_slow(&self, sq: usize, by: usize) -> bool {
        let opp = by ^ 1;
        for d in 0..10 {
            let a = NEIGHBOR[opp][sq][d];
            if a < 0 {
                continue;
            }
            let a = a as usize;
            let p = self.board[a];
            if p != 0 {
                if color_of(p) == by {
                    let pt = type_of(p) as usize;
                    if (STEP_MASK[pt] | SLIDE_MASK[pt]) & (1 << d) != 0 {
                        return true;
                    }
                }
                continue;
            }
            if d >= 8 {
                continue;
            }
            let mut s = a;
            loop {
                let n = NEIGHBOR[opp][s][d];
                if n < 0 {
                    break;
                }
                s = n as usize;
                let p = self.board[s];
                if p != 0 {
                    if color_of(p) == by && SLIDE_MASK[type_of(p) as usize] & (1 << d) != 0 {
                        return true;
                    }
                    break;
                }
            }
        }
        false
    }

    /// Check from the post-move occupancy without changing history, hands or hash.
    /// This accepts pseudo-legal moves; callers must still check king safety.
    pub fn gives_check(&mut self, m: Move) -> bool {
        let king = self.king[self.side ^ 1];
        if king == NO_SQ { return false; }
        // 実験 速さ8 X2（cargo の機能 v_chkfast）：自分の手番では相手玉に王手はかかっていないので、王手になるのは
        // 動いた駒の利きか、動く元が開いた線だけ。駒打ちと、動く元が相手玉の縦横・斜めの線の上にない手は、動いた駒の利きだけを調べる
        if cfg!(feature = "v_chkfast") {
            use crate::bb::BB;
            let to = mv_to(m);
            let fast = if mv_is_drop(m) {
                Some((mv_drop_pt(m), self.occ | (1u128 << to)))
            } else {
                let from = mv_from(m);
                if (BB.rook_reach[king] | BB.bishop_reach[king]) >> from & 1 == 0 {
                    let pt = type_of(self.board[from]);
                    Some((if mv_is_promo(m) { pt + PROMOTE } else { pt }, (self.occ & !(1u128 << from)) | (1u128 << to)))
                } else {
                    None
                }
            };
            if let Some((pt, occ)) = fast {
                return Self::piece_hits(self.side, pt, to, occ, king);
            }
        }
        if cfg!(feature = "v_bbchk") {
            // 実験 速さ4 V21：盤を書き換えず、自分の駒の印の写しを、動いた駒の分だけ直して調べる（値は同じ）
            let us = self.side;
            let to = mv_to(m);
            let mut b = self.bb[us];
            let mut occ = self.occ | (1u128 << to);
            if mv_is_drop(m) {
                b[mv_drop_pt(m) as usize] |= 1u128 << to;
            } else {
                let from = mv_from(m);
                let pt = type_of(self.board[from]) as usize;
                b[pt] &= !(1u128 << from);
                occ &= !(1u128 << from);
                b[if mv_is_promo(m) { pt + PROMOTE as usize } else { pt }] |= 1u128 << to;
            }
            return Self::attacked_by_sets(&b, occ, king, us);
        }
        let to = mv_to(m);
        let captured = self.board[to];
        let from = if mv_is_drop(m) { NO_SQ } else { mv_from(m) };
        let moving = if from == NO_SQ {
            make_piece(self.side, mv_drop_pt(m))
        } else {
            let pc = self.board[from];
            self.set_sq(from, 0);
            if mv_is_promo(m) { pc + PROMOTE } else { pc }
        };
        self.set_sq(to, moving);
        let result = self.attacked(king, self.side);
        self.set_sq(to, captured);
        if from != NO_SQ {
            self.set_sq(from, if mv_is_promo(m) { moving - PROMOTE } else { moving });
        }
        result
    }

    /// 実験V11：駒を取らない手が自玉を王手にさらさないかを、盤を一時的に書き換えて調べる（`do_move_legal` と同じ判定）。
    /// 王手をかけられていない局面の、王手にならない手だけに使う（打ち歩詰めは王手の手なので、ここでは起きない）
    pub fn is_legal_quiet(&mut self, m: Move) -> bool {
        if mv_is_drop(m) { return true; }
        let us = self.side;
        let from = mv_from(m);
        let to = mv_to(m);
        let pc = self.board[from];
        let moving = if mv_is_promo(m) { pc + PROMOTE } else { pc };
        self.set_sq(from, 0);
        self.set_sq(to, moving);
        let k = if from == self.king[us] { to } else { self.king[us] };
        let ok = k == NO_SQ || !self.attacked(k, us ^ 1);
        self.set_sq(to, 0);
        self.set_sq(from, pc);
        ok
    }

    /// 実験V10：手 m が `gen_moves` の作る疑似合法手に含まれるかを、手を作らずに調べる（置換表の手の確かめ用）
    pub fn is_pseudo_legal(&self, m: Move) -> bool {
        if m == MOVE_NONE || m >> 15 != 0 {
            return false;
        }
        let us = self.side;
        let to = mv_to(m);
        if to >= 81 || (self.board[to] != 0 && color_of(self.board[to]) == us) {
            return false;
        }
        if mv_is_drop(m) {
            let pt = mv_drop_pt(m);
            if mv_is_promo(m) || !(PAWN..=GOLD).contains(&pt) || self.hand[us][pt as usize] == 0 || self.board[to] != 0 {
                return false;
            }
            let rr = rel_rank(us, to % 9);
            return match pt {
                PAWN => {
                    let own_pawn = make_piece(us, PAWN);
                    rr != 0 && !(0..9).any(|r| self.board[(to / 9) * 9 + r] == own_pawn)
                }
                LANCE => rr != 0,
                KNIGHT => rr > 1,
                _ => true,
            };
        }
        let from = mv_from(m);
        let p = self.board[from];
        if p == 0 || color_of(p) != us {
            return false;
        }
        let pt = type_of(p);
        let mut reach = false;
        let mut mask = STEP_MASK[pt as usize];
        while mask != 0 && !reach {
            let d = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            reach = NEIGHBOR[us][from][d] == to as i8;
        }
        let mut mask = SLIDE_MASK[pt as usize];
        while mask != 0 && !reach {
            let d = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let mut sq = from;
            loop {
                let n = NEIGHBOR[us][sq][d];
                if n < 0 {
                    break;
                }
                if n == to as i8 {
                    reach = true;
                    break;
                }
                if self.board[n as usize] != 0 {
                    break;
                }
                sq = n as usize;
            }
        }
        if !reach {
            return false;
        }
        // 成り・不成は push_moves と同じ決まり
        let zone = can_promote(pt) && (rel_rank(us, from % 9) <= 2 || rel_rank(us, to % 9) <= 2);
        if mv_is_promo(m) {
            return zone;
        }
        if zone {
            let rr = rel_rank(us, to % 9);
            return match pt {
                PAWN | LANCE => rr != 0,
                KNIGHT => rr > 1,
                _ => true,
            };
        }
        true
    }

    /// Exact one-ply checkmate, including quiet checks and legal drops.
    /// The input position is restored on every path; pawn-drop mate is rejected.
    /// 実験 速い1手詰め（10/31）：答え（返す手も）は `mate_in_one_slow` と同じ。
    /// 駒打ちは玉に利く升だけを調べ、逃げ道は手を作らずに `has_evasion` で調べる。
    pub fn mate_in_one(&mut self) -> Option<Move> {
        let us = self.side;
        let them = us ^ 1;
        let ek = self.king[them];
        if ek == NO_SQ {
            return None;
        }
        // 王手になりうるのは、移動元か移動先が、相手の玉から見て縦・横・斜めの線上か桂の位置にある手だけ
        let mut lines = 0u128;
        for d in 0..10 {
            let mut s = ek;
            loop {
                let n = NEIGHBOR[them][s][d];
                if n < 0 {
                    break;
                }
                s = n as usize;
                lines |= 1 << s;
                if d >= 8 {
                    break;
                }
            }
        }
        let mut moves = MoveList::new();
        self.gen_board_moves(&mut moves, false);
        for i in 0..moves.len {
            let m = moves.moves[i];
            if lines & (1 << mv_from(m) | 1 << mv_to(m)) == 0 { continue; }
            if !self.gives_check(m) || !self.do_move_legal(m) { continue; }
            let escape = self.has_evasion();
            self.undo_move();
            if !escape { return Some(m); }
        }
        // 歩を打つ王手は、詰みなら打ち歩詰めで指せないので調べない（`mate_in_one_slow` でも返らない）
        for pt in LANCE..=GOLD {
            if self.hand[us][pt as usize] == 0 {
                continue;
            }
            // pt を打つと相手の玉に利く空き升
            let mut mask = 0u128;
            let mut steps = STEP_MASK[pt as usize];
            while steps != 0 {
                let d = steps.trailing_zeros() as usize;
                steps &= steps - 1;
                let s = NEIGHBOR[them][ek][d];
                if s >= 0 && self.board[s as usize] == 0 {
                    mask |= 1 << s;
                }
            }
            let mut slides = SLIDE_MASK[pt as usize];
            while slides != 0 {
                let d = slides.trailing_zeros() as usize;
                slides &= slides - 1;
                let mut s = ek;
                loop {
                    let n = NEIGHBOR[them][s][d];
                    if n < 0 || self.board[n as usize] != 0 {
                        break;
                    }
                    s = n as usize;
                    mask |= 1 << s;
                }
            }
            while mask != 0 {
                let to = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let rr = rel_rank(us, to % 9);
                let ok = match pt {
                    LANCE => rr != 0,
                    KNIGHT => rr > 1,
                    _ => true,
                };
                let m = make_drop(pt, to);
                if !ok || !self.do_move_legal(m) { continue; }
                let escape = self.has_evasion();
                self.undo_move();
                if !escape { return Some(m); }
            }
        }
        None
    }

    /// 手番 by の駒のうち、升 sq に利いている駒の升（方向ごとに最大1つなので最大10）
    fn attackers_of(&self, sq: usize, by: usize, out: &mut [usize; 10]) -> usize {
        let opp = by ^ 1;
        let mut n = 0;
        for d in 0..10 {
            let a = NEIGHBOR[opp][sq][d];
            if a < 0 {
                continue;
            }
            let a = a as usize;
            let p = self.board[a];
            if p != 0 {
                if color_of(p) == by {
                    let pt = type_of(p) as usize;
                    if (STEP_MASK[pt] | SLIDE_MASK[pt]) & (1 << d) != 0 {
                        out[n] = a;
                        n += 1;
                    }
                }
                continue;
            }
            if d >= 8 {
                continue;
            }
            let mut s = a;
            loop {
                let next = NEIGHBOR[opp][s][d];
                if next < 0 {
                    break;
                }
                s = next as usize;
                let p = self.board[s];
                if p != 0 {
                    if color_of(p) == by && SLIDE_MASK[type_of(p) as usize] & (1 << d) != 0 {
                        out[n] = s;
                        n += 1;
                    }
                    break;
                }
            }
        }
        n
    }

    /// 手番側の駒を from から to へ動かしても、自玉が王手にならないか（盤を一時的に書き換えて調べる）
    fn move_keeps_king_safe(&mut self, from: usize, to: usize) -> bool {
        let us = self.side;
        let pc = self.board[from];
        let cap = self.board[to];
        self.set_sq(from, 0);
        self.set_sq(to, pc);
        let k = if from == self.king[us] { to } else { self.king[us] };
        let ok = !self.attacked(k, us ^ 1);
        self.set_sq(to, cap);
        self.set_sq(from, pc);
        ok
    }

    /// 王手をかけられている手番側に、合法手があるか（手を作らずに調べる。`has_legal_move` と違い打ち歩詰めも見る）
    fn has_evasion(&mut self) -> bool {
        let us = self.side;
        let them = us ^ 1;
        let k = self.king[us];
        // 玉が動く（取る手も含む）
        let mut steps = STEP_MASK[KING as usize];
        while steps != 0 {
            let d = steps.trailing_zeros() as usize;
            steps &= steps - 1;
            let to = NEIGHBOR[us][k][d];
            if to < 0 {
                continue;
            }
            let to = to as usize;
            let t = self.board[to];
            if t != 0 && color_of(t) == us {
                continue;
            }
            if self.move_keeps_king_safe(k, to) {
                return true;
            }
        }
        let mut checkers = [0usize; 10];
        if self.attackers_of(k, them, &mut checkers) != 1 {
            return false;
        }
        let c = checkers[0];
        // 王手をかけた駒を、玉以外の駒で取る（成り・不成のどちらかは必ず指せる）
        let mut att = [0usize; 10];
        let na = self.attackers_of(c, us, &mut att);
        for &a in &att[..na] {
            if a != k && self.move_keeps_king_safe(a, c) {
                return true;
            }
        }
        // 飛び道具の王手なら、間の升に打つ・動く
        let mut between = [0usize; 8];
        let mut nb = 0;
        for d in 0..8 {
            let mut s = k;
            nb = 0;
            loop {
                let n = NEIGHBOR[us][s][d];
                if n < 0 {
                    break;
                }
                s = n as usize;
                if self.board[s] != 0 {
                    break;
                }
                between[nb] = s;
                nb += 1;
            }
            if s == c {
                break;
            }
            nb = 0;
        }
        if nb == 0 {
            return false;
        }
        let mut pawn_files = 0u16;
        if self.hand[us][PAWN as usize] > 0 {
            let own_pawn = make_piece(us, PAWN);
            for f in 0..9 {
                if (0..9).any(|r| self.board[f * 9 + r] == own_pawn) {
                    pawn_files |= 1 << f;
                }
            }
        }
        for &s in &between[..nb] {
            let rr = rel_rank(us, s % 9);
            for pt in PAWN..=GOLD {
                if self.hand[us][pt as usize] == 0 {
                    continue;
                }
                let ok = match pt {
                    PAWN => rr != 0 && pawn_files & (1 << (s / 9)) == 0,
                    LANCE => rr != 0,
                    KNIGHT => rr > 1,
                    _ => true,
                };
                if !ok {
                    continue;
                }
                // 相手の玉の前に歩を打つ手は、打ち歩詰めになりうるので指して確かめる
                if pt == PAWN && NEIGHBOR[us][s][0] == self.king[them] as i8 {
                    if self.do_move_legal(make_drop(PAWN, s)) {
                        self.undo_move();
                        return true;
                    }
                    continue;
                }
                return true;
            }
            let na = self.attackers_of(s, us, &mut att);
            for &a in &att[..na] {
                if a != k && self.move_keeps_king_safe(a, s) {
                    return true;
                }
            }
        }
        false
    }

    /// 前の1手詰めの判定（すべての手を作り、王手のたびに相手の手もすべて指して確かめる）。テストで答えを比べる用
    #[cfg(test)]
    pub fn mate_in_one_slow(&mut self) -> Option<Move> {
        let mut moves = MoveList::new();
        self.gen_moves(&mut moves, false);
        for i in 0..moves.len {
            let m = moves.moves[i];
            if !self.gives_check(m) || !self.do_move_legal(m) { continue; }
            let mut replies = MoveList::new();
            self.gen_moves(&mut replies, false);
            let mut escape = false;
            for j in 0..replies.len {
                if self.do_move_legal(replies.moves[j]) {
                    self.undo_move();
                    escape = true;
                    break;
                }
            }
            self.undo_move();
            if !escape { return Some(m); }
        }
        None
    }

    /// 直前の指し手（なければ MOVE_NONE）
    #[inline]
    pub fn last_move(&self) -> Move {
        self.history.last().map(|s| s.mv).unwrap_or(MOVE_NONE)
    }

    /// 静的交換評価（SEE）: 升 to での駒の取り合いを最後まで続けたときの、指す側の損得
    pub fn see(&self, m: Move) -> i32 { self.see_impl(m, false) }

    /// Shogi exchange values include the captured piece returning to hand unpromoted.
    pub fn see_with_hand(&self, m: Move) -> i32 { self.see_impl(m, true) }

    /// SEE が t 以上か（結果は `see_impl(m, with_hand) >= t` と同じ）。実験 速さ4 V14（cargo の機能 v_seefast）で使う。
    /// 取り合いの値は「最初に取った分」以下で、「取った駒 − 動かした駒（成る前）」以上になるので、そこで決まるときは数えない
    pub fn see_ge(&self, m: Move, t: i32, with_hand: bool) -> bool {
        let values = if with_hand { &CAPTURE_VALUE } else { &SEE_BOARD_VALUE };
        let (hi, lo) = if mv_is_drop(m) {
            (0, -values[mv_drop_pt(m) as usize])
        } else {
            let p = self.board[mv_from(m)];
            let moving = if mv_is_promo(m) { p + PROMOTE } else { p };
            let v = values[type_of(self.board[mv_to(m)]) as usize];
            (v + values[type_of(moving) as usize] - values[type_of(p) as usize], v - values[type_of(p) as usize])
        };
        if lo >= t {
            return true;
        }
        if hi < t {
            return false;
        }
        self.see_impl(m, with_hand) >= t
    }

    #[inline]
    fn see_impl(&self, m: Move, with_hand: bool) -> i32 {
        if cfg!(feature = "v_bbsee") {
            self.see_impl_bb(m, with_hand)
        } else if cfg!(feature = "v_seefast") {
            self.see_impl_ray(m, with_hand)
        } else {
            self.see_impl_slow(m, with_hand)
        }
    }

    /// 実験 速さ4 V18（cargo の機能 v_bbsee）：取り合いの升に利いている駒を印で一度に求め、安い順・同じなら方向の順に選ぶ。
    /// 選ぶ駒（`least_attacker` と同じ）と結果は `see_impl_slow` と同じ
    fn see_impl_bb(&self, m: Move, with_hand: bool) -> i32 {
        use crate::bb::BB;
        let values = if with_hand { &CAPTURE_VALUE } else { &SEE_BOARD_VALUE };
        let order = if with_hand { &CAPTURE_VALUE } else { &LEAST_ATTACKER_ORDER };
        let to = mv_to(m);
        let mut occ = self.occ;
        let mut gain = [0i32; 40];
        let moving;
        if mv_is_drop(m) {
            moving = make_piece(self.side, mv_drop_pt(m));
            gain[0] = 0;
        } else {
            let p = self.board[mv_from(m)];
            moving = if mv_is_promo(m) { p + PROMOTE } else { p };
            gain[0] = values[type_of(self.board[to]) as usize] + (values[type_of(moving) as usize] - values[type_of(p) as usize]);
            occ &= !(1u128 << mv_from(m));
        }
        let mut on_square = values[type_of(moving) as usize];
        let mut side = self.side ^ 1;
        let mut d = 0;
        while d < 38 {
            let mut a = self.attackers_bb(to, side, occ);
            if a == 0 {
                break;
            }
            // 動いていない駒は元の升にいるので、駒の種類は self.board で分かる
            let mut best = (i32::MAX, 255u8, 0usize);
            while a != 0 {
                let s = a.trailing_zeros() as usize;
                a &= a - 1;
                let key = (order[type_of(self.board[s]) as usize], BB.dir[side][to][s]);
                if key < (best.0, best.1) {
                    best = (key.0, key.1, s);
                }
            }
            let sq = best.2;
            d += 1;
            gain[d] = on_square - gain[d - 1];
            if (-gain[d - 1]).max(gain[d]) < 0 {
                break;
            }
            on_square = values[type_of(self.board[sq]) as usize];
            occ &= !(1u128 << sq);
            side ^= 1;
        }
        while d > 0 {
            gain[d - 1] = -((-gain[d - 1]).max(gain[d]));
            d -= 1;
        }
        gain[0]
    }

    /// 実験 速さ4 V14：取り合いの升から見た8本の線の、いちばん近い駒の升を最初に1回だけ調べ、取った駒の後ろだけ調べ直す。
    /// 取る駒の選び方（安い順、同じなら方向の順）と結果は `see_impl_slow` と同じ
    fn see_impl_ray(&self, m: Move, with_hand: bool) -> i32 {
        let values = if with_hand { &CAPTURE_VALUE } else { &SEE_BOARD_VALUE };
        let order = if with_hand { &CAPTURE_VALUE } else { &LEAST_ATTACKER_ORDER };
        let to = mv_to(m);
        let mut board = self.board;
        let mut gain = [0i32; 40];
        let moving;
        if mv_is_drop(m) {
            moving = make_piece(self.side, mv_drop_pt(m));
            gain[0] = 0;
        } else {
            let p = board[mv_from(m)];
            moving = if mv_is_promo(m) { p + PROMOTE } else { p };
            gain[0] = values[type_of(board[to]) as usize] + (values[type_of(moving) as usize] - values[type_of(p) as usize]);
            board[mv_from(m)] = 0;
        }
        board[to] = moving;
        // 線 g（先手の向きの方向 0〜7）ごとの、いちばん近い駒の升（なければ NO_SQ）
        let mut first = [NO_SQ as u8; 8];
        for g in 0..8 {
            first[g] = ray_first(&board, to, g);
        }
        let mut on_square = values[type_of(moving) as usize];
        let mut side = self.side ^ 1;
        let mut d = 0;
        while d < 38 {
            let Some((sq, p, g)) = least_attacker_ray(&board, to, side, order, &first) else { break };
            d += 1;
            gain[d] = on_square - gain[d - 1];
            if (-gain[d - 1]).max(gain[d]) < 0 {
                break;
            }
            on_square = values[type_of(p) as usize];
            board[sq] = 0;
            board[to] = p;
            side ^= 1;
            if g < 8 {
                first[g] = ray_first(&board, sq, g);
            }
        }
        while d > 0 {
            gain[d - 1] = -((-gain[d - 1]).max(gain[d]));
            d -= 1;
        }
        gain[0]
    }

    fn see_impl_slow(&self, m: Move, with_hand: bool) -> i32 {
        let values = if with_hand { &CAPTURE_VALUE } else { &SEE_BOARD_VALUE };
        let to = mv_to(m);
        let mut board = self.board;
        let mut gain = [0i32; 40];
        let moving;
        if mv_is_drop(m) {
            moving = make_piece(self.side, mv_drop_pt(m));
            gain[0] = 0;
        } else {
            let p = board[mv_from(m)];
            moving = if mv_is_promo(m) { p + PROMOTE } else { p };
            gain[0] = values[type_of(board[to]) as usize] + (values[type_of(moving) as usize] - values[type_of(p) as usize]);
            board[mv_from(m)] = 0;
        }
        board[to] = moving;
        let mut on_square = values[type_of(moving) as usize];
        let mut side = self.side ^ 1;
        let mut d = 0;
        while d < 38 {
            let Some((sq, p)) = least_attacker(&board, to, side, with_hand) else { break };
            d += 1;
            gain[d] = on_square - gain[d - 1];
            // どちらを選んでも損なら打ち切ってよい
            if (-gain[d - 1]).max(gain[d]) < 0 {
                break;
            }
            on_square = values[type_of(p) as usize];
            board[sq] = 0;
            board[to] = p;
            side ^= 1;
        }
        while d > 0 {
            gain[d - 1] = -((-gain[d - 1]).max(gain[d]));
            d -= 1;
        }
        gain[0]
    }

    #[inline]
    pub fn in_check(&self) -> bool {
        let k = self.king[self.side];
        k != NO_SQ && self.attacked(k, self.side ^ 1)
    }

    #[inline]
    fn push_moves(list: &mut MoveList, us: usize, pt: u8, from: usize, to: usize) {
        if can_promote(pt) && (rel_rank(us, from % 9) <= 2 || rel_rank(us, to % 9) <= 2) {
            list.push(make_move(from, to, true));
            let rr = rel_rank(us, to % 9);
            let must = match pt {
                PAWN | LANCE => rr == 0,
                KNIGHT => rr <= 1,
                _ => false,
            };
            if !must {
                list.push(make_move(from, to, false));
            }
        } else {
            list.push(make_move(from, to, false));
        }
    }

    /// 疑似合法手を生成する（自玉が取られる手も含む）。
    /// captures_only の場合は駒を取る手だけ。
    pub fn gen_moves(&self, list: &mut MoveList, captures_only: bool) {
        self.gen_board_moves(list, captures_only);
        if captures_only {
            return;
        }
        self.gen_drops(list);
    }

    /// 盤上の駒を動かす疑似合法手（`gen_moves` の前半。順番も同じ）
    #[inline(always)]
    fn gen_board_moves(&self, list: &mut MoveList, captures_only: bool) {
        let us = self.side;
        if cfg!(feature = "v_bbgen") {
            // 実験 速さ4 V19：自分の駒のある升だけを、升の番号の小さい順にたどる（順番は下と同じ）
            let mut own = self.bb[us].iter().fold(0u128, |a, &b| a | b);
            while own != 0 {
                let from = own.trailing_zeros() as usize;
                own &= own - 1;
                self.gen_piece_moves(list, us, from, type_of(self.board[from]), captures_only);
            }
            return;
        }
        for from in 0..81 {
            let p = self.board[from];
            if p == 0 || color_of(p) != us {
                continue;
            }
            self.gen_piece_moves(list, us, from, type_of(p), captures_only);
        }
    }

    /// 升 from の駒（手番 us、駒種 pt）を動かす疑似合法手
    #[inline(always)]
    fn gen_piece_moves(&self, list: &mut MoveList, us: usize, from: usize, pt: u8, captures_only: bool) {
        {
            let mut mask = STEP_MASK[pt as usize];
            while mask != 0 {
                let d = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let to = NEIGHBOR[us][from][d];
                if to < 0 {
                    continue;
                }
                let to = to as usize;
                let t = self.board[to];
                if t != 0 {
                    if color_of(t) == us {
                        continue;
                    }
                } else if captures_only {
                    continue;
                }
                Self::push_moves(list, us, pt, from, to);
            }

            let mut mask = SLIDE_MASK[pt as usize];
            while mask != 0 {
                let d = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let mut sq = from;
                loop {
                    let to = NEIGHBOR[us][sq][d];
                    if to < 0 {
                        break;
                    }
                    let to = to as usize;
                    let t = self.board[to];
                    if t != 0 {
                        if color_of(t) != us {
                            Self::push_moves(list, us, pt, from, to);
                        }
                        break;
                    }
                    if !captures_only {
                        Self::push_moves(list, us, pt, from, to);
                    }
                    sq = to;
                }
            }
        }
    }

    /// 駒打ちの疑似合法手（`gen_moves` の後半。順番も同じ）
    #[inline(always)]
    fn gen_drops(&self, list: &mut MoveList) {
        let us = self.side;
        if cfg!(feature = "v_bbgen") {
            // 実験 速さ4 V19：空いている升のうち打てる段の升だけを、升の番号の小さい順にたどる（順番は下と同じ）
            use crate::bb::{ALL, DROP_OK, FILE};
            let empty = !self.occ & ALL;
            let mut pawn_files = 0u128;
            if self.hand[us][PAWN as usize] > 0 {
                let pawns = self.bb[us][PAWN as usize];
                for f in 0..9 {
                    if pawns & FILE[f] != 0 {
                        pawn_files |= FILE[f];
                    }
                }
            }
            for pt in PAWN..=GOLD {
                if self.hand[us][pt as usize] == 0 {
                    continue;
                }
                let mut t = empty & DROP_OK[us][pt as usize];
                if pt == PAWN {
                    t &= !pawn_files;
                }
                while t != 0 {
                    let to = t.trailing_zeros() as usize;
                    t &= t - 1;
                    list.push(make_drop(pt, to));
                }
            }
            return;
        }
        let mut pawn_files = 0u16;
        if self.hand[us][PAWN as usize] > 0 {
            let own_pawn = make_piece(us, PAWN);
            for f in 0..9 {
                if (0..9).any(|r| self.board[f * 9 + r] == own_pawn) {
                    pawn_files |= 1 << f;
                }
            }
        }
        for pt in PAWN..=GOLD {
            if self.hand[us][pt as usize] == 0 {
                continue;
            }
            for to in 0..81 {
                if self.board[to] != 0 {
                    continue;
                }
                let rr = rel_rank(us, to % 9);
                let ok = match pt {
                    PAWN => rr != 0 && pawn_files & (1 << (to / 9)) == 0,
                    LANCE => rr != 0,
                    KNIGHT => rr > 1,
                    _ => true,
                };
                if ok {
                    list.push(make_drop(pt, to));
                }
            }
        }
    }

    /// 疑似合法手を指し、合法なら true（指したまま）、非合法なら元に戻して false。
    /// 王手放置と打ち歩詰めを判定する。
    pub fn do_move_legal(&mut self, m: Move) -> bool {
        let us = self.side;
        self.do_move(m);
        let k = self.king[us];
        if k != NO_SQ && self.attacked(k, us ^ 1) {
            self.undo_move();
            return false;
        }
        if mv_is_drop(m) && mv_drop_pt(m) == PAWN {
            let ek = self.king[us ^ 1];
            if ek != NO_SQ && NEIGHBOR[us][mv_to(m)][0] == ek as i8 && !self.has_legal_move() {
                self.undo_move();
                return false;
            }
        }
        true
    }

    /// `do_move_legal` と同じ結果。in_check は指す前に手番側が王手をかけられているか。
    /// 実験 速さ7（cargo の機能 v_legalfast、Gemini の分析1）：王手をかけられていなければ、自玉が王手になりうるのは
    /// 玉の手と、玉から縦・横・斜めの線上にある駒の手だけなので、それ以外の手（駒打ちを含む）は王手放置の判定を省く
    #[inline]
    pub fn do_move_legal_ic(&mut self, m: Move, in_check: bool) -> bool {
        if !cfg!(feature = "v_legalfast") || in_check {
            return self.do_move_legal(m);
        }
        let us = self.side;
        let k = self.king[us];
        if k == NO_SQ {
            return self.do_move_legal(m);
        }
        if !mv_is_drop(m) {
            let from = mv_from(m);
            if from == k || (crate::bb::BB.rook_reach[k] | crate::bb::BB.bishop_reach[k]) >> from & 1 != 0 {
                return self.do_move_legal(m);
            }
        }
        self.do_move(m);
        if mv_is_drop(m) && mv_drop_pt(m) == PAWN {
            let ek = self.king[us ^ 1];
            if ek != NO_SQ && NEIGHBOR[us][mv_to(m)][0] == ek as i8 && !self.has_legal_move() {
                self.undo_move();
                return false;
            }
        }
        true
    }

    /// 手番側に合法手があるか（打ち歩詰めの判定用。ここでは打ち歩詰め自体は無視する）
    fn has_legal_move(&mut self) -> bool {
        let mut list = MoveList::new();
        self.gen_moves(&mut list, false);
        let us = self.side;
        for i in 0..list.len {
            self.do_move(list.moves[i]);
            let k = self.king[us];
            let ok = k == NO_SQ || !self.attacked(k, us ^ 1);
            self.undo_move();
            if ok {
                return true;
            }
        }
        false
    }

    pub fn legal_moves(&mut self) -> Vec<Move> {
        let mut list = MoveList::new();
        self.gen_moves(&mut list, false);
        let mut out = Vec::new();
        for i in 0..list.len {
            let m = list.moves[i];
            if self.do_move_legal(m) {
                self.undo_move();
                out.push(m);
            }
        }
        out
    }

    /// 探索中の同一局面の出現（千日手）を検出する。
    pub fn is_repetition(&self) -> bool {
        let n = self.history.len();
        let mut j = n;
        let mut count = 0;
        while j > 0 && count < 256 {
            j -= 1;
            count += 1;
            let st = &self.history[j];
            if st.mv == MOVE_NONE {
                break;
            }
            if (n - j) % 2 == 0 && st.key == self.key {
                return true;
            }
        }
        false
    }

    /// 手番側が入玉宣言（CSA ルール、27点法）の条件を満たすか（持ち時間の条件は GUI・サーバーが扱う）。
    /// 玉が敵陣にいる、敵陣に玉以外の自分の駒が 10 枚以上、敵陣の駒と持ち駒の点数（飛・角と成り駒は 5点、ほかは 1点）が
    /// 先手 28点以上・後手 27点以上、王手をかけられていない。玉の位置を先に調べるので、ふだんはすぐ false を返す。
    pub fn can_declare(&self) -> bool {
        let us = self.side;
        let k = self.king[us];
        if k == NO_SQ || rel_rank(us, k % 9) > 2 {
            return false;
        }
        let mut count = 0;
        let mut points = 0;
        for sq in 0..81 {
            let p = self.board[sq];
            if p == 0 || color_of(p) != us || rel_rank(us, sq % 9) > 2 {
                continue;
            }
            let pt = type_of(p);
            if pt == KING {
                continue;
            }
            count += 1;
            points += if matches!(unpromote(pt), BISHOP | ROOK) { 5 } else { 1 };
        }
        if count < 10 {
            return false;
        }
        for pt in PAWN..=GOLD {
            let n = self.hand[us][pt as usize] as i32;
            points += if pt == BISHOP || pt == ROOK { 5 * n } else { n };
        }
        points >= if us == BLACK { 28 } else { 27 } && !self.in_check()
    }

    /// 同じ局面の繰り返しの結果（cargo の機能 perpetual_check で使う）。
    /// None = 繰り返しでない、Some(0) = 千日手（引き分け）、
    /// Some(1) = 手番側の勝ち（相手が王手をかけ続けた）、Some(-1) = 手番側の負け（手番側が王手をかけ続けた）。
    /// 繰り返しを見つけたときだけ、写した局面で手を戻しながら、その間の王手の有無を調べる。
    pub fn repetition_result(&self) -> Option<i32> {
        let n = self.history.len();
        let mut j = n;
        let mut count = 0;
        let mut len = None;
        // 実験 速さ6 V27（cargo の機能 v_rep2）：2手おきに、いちばん新しいヌルムーブの後だけを調べる（下の調べ方と同じ結果）
        if cfg!(feature = "v_rep2") {
            let lo = self.rep_floor.max(n.saturating_sub(256));
            let mut t = n;
            while t >= lo + 2 {
                t -= 2;
                if self.history[t].key == self.key {
                    len = Some(n - t);
                    break;
                }
            }
            j = 0;
        }
        while j > 0 && count < 256 {
            j -= 1;
            count += 1;
            let st = &self.history[j];
            if st.mv == MOVE_NONE {
                break;
            }
            if (n - j) % 2 == 0 && st.key == self.key {
                len = Some(n - j);
                break;
            }
        }
        let len = len?;
        let mut p = self.clone();
        let (mut us_checked, mut them_checked) = (true, true);
        for k in 0..len {
            // k が偶数: 手番側が指す局面（王手されていれば、直前の相手の手が王手）。奇数: 相手が指す局面
            if k % 2 == 0 {
                us_checked &= p.in_check();
            } else {
                them_checked &= p.in_check();
            }
            p.undo_move();
        }
        Some(if us_checked { 1 } else if them_checked { -1 } else { 0 })
    }

    pub fn parse_usi_move(&mut self, s: &str) -> Option<Move> {
        let b = s.as_bytes();
        if b.len() < 4 {
            return None;
        }
        let m = if b[1] == b'*' {
            let (_, pt) = char_to_piece(b[0] as char)?;
            make_drop(pt, parse_sq(b[2], b[3])?)
        } else {
            let from = parse_sq(b[0], b[1])?;
            let to = parse_sq(b[2], b[3])?;
            make_move(from, to, b.len() >= 5 && b[4] == b'+')
        };
        // 指定された手だけを合法性判定する。全候補を指して戻す必要はない。
        let mut list = MoveList::new();
        self.gen_moves(&mut list, false);
        if list.moves[..list.len].contains(&m) && self.do_move_legal(m) {
            self.undo_move();
            Some(m)
        } else {
            None
        }
    }

    pub fn display(&self) -> String {
        const NAMES: [&str; 15] =
            ["・", "歩", "香", "桂", "銀", "角", "飛", "金", "玉", "と", "杏", "圭", "全", "馬", "龍"];
        let hand_str = |c: usize| {
            let mut s = String::new();
            for pt in (PAWN..=GOLD).rev() {
                let n = self.hand[c][pt as usize];
                if n > 0 {
                    s += NAMES[pt as usize];
                    if n > 1 {
                        s += &n.to_string();
                    }
                }
            }
            if s.is_empty() {
                s = "なし".into();
            }
            s
        };
        let mut out = format!("後手の持駒: {}\n  ９ ８ ７ ６ ５ ４ ３ ２ １\n", hand_str(WHITE));
        for r in 0..9 {
            out += "|";
            for f in (0..9).rev() {
                let p = self.board[f * 9 + r];
                if p == 0 {
                    out += " ・";
                } else {
                    out += if color_of(p) == WHITE { "v" } else { " " };
                    out += NAMES[type_of(p) as usize];
                }
            }
            out += &format!("| {}\n", (b'a' + r as u8) as char);
        }
        out += &format!("先手の持駒: {}\n", hand_str(BLACK));
        out += &format!("手番: {}  key: {:016x}\n", if self.side == BLACK { "先手" } else { "後手" }, self.key);
        out
    }
}

/// 升 sq に利いている手番 by の駒のうち、いちばん安い駒（SEE 用）。駒の後ろの利き（X線）も盤から駒を除けば自然に反映される
/// 升 sq から先手の向きの方向 g へ進んだとき、いちばん近い駒の升（なければ NO_SQ）
#[inline]
fn ray_first(board: &[u8; 81], sq: usize, g: usize) -> u8 {
    let mut s = sq;
    loop {
        let n = NEIGHBOR[BLACK][s][g];
        if n < 0 {
            return NO_SQ as u8;
        }
        s = n as usize;
        if board[s] != 0 {
            return s as u8;
        }
    }
}

/// `least_attacker` と同じ駒を返す（線ごとのいちばん近い駒 first を使う）。3つ目は、その駒のいた線（桂は 8）
#[inline]
fn least_attacker_ray(board: &[u8; 81], sq: usize, by: usize, order: &[i32; 15], first: &[u8; 8]) -> Option<(usize, u8, usize)> {
    let opp = by ^ 1;
    let mut best: Option<(usize, u8, usize)> = None;
    for d in 0..10 {
        let (s, mask, g) = if d < 8 {
            // NEIGHBOR[後手][升][d] は NEIGHBOR[先手][升][7 − d] と同じ升
            let g = if opp == BLACK { d } else { 7 - d };
            let s = first[g] as usize;
            if s == NO_SQ {
                continue;
            }
            let pt = type_of(board[s]) as usize;
            let mask = if s as i8 == NEIGHBOR[opp][sq][d] { STEP_MASK[pt] | SLIDE_MASK[pt] } else { SLIDE_MASK[pt] };
            (s, mask, g)
        } else {
            let a = NEIGHBOR[opp][sq][d];
            if a < 0 || board[a as usize] == 0 {
                continue;
            }
            let pt = type_of(board[a as usize]) as usize;
            (a as usize, STEP_MASK[pt] | SLIDE_MASK[pt], 8)
        };
        let p = board[s];
        if color_of(p) == by && mask & (1 << d) != 0
            && best.map_or(true, |(_, b, _)| order[type_of(p) as usize] < order[type_of(b) as usize])
        {
            best = Some((s, p, g));
        }
    }
    best
}

/// SEE の盤上の駒の値（持ち駒を数えないとき）
const SEE_BOARD_VALUE: [i32; 15] = [0, 90, 315, 405, 495, 855, 990, 540, 20000, 540, 540, 540, 540, 945, 1395];
/// SEE で取り返す駒を選ぶ順（持ち駒を数えないとき）
const LEAST_ATTACKER_ORDER: [i32; 15] = [0, 1, 2, 3, 4, 7, 8, 5, 20, 5, 5, 5, 5, 9, 10];

fn least_attacker(board: &[u8; 81], sq: usize, by: usize, with_hand: bool) -> Option<(usize, u8)> {
    let order = if with_hand { &CAPTURE_VALUE } else { &LEAST_ATTACKER_ORDER };
    let opp = by ^ 1;
    let mut best: Option<(usize, u8)> = None;
    let mut consider = |s: usize, p: u8, best: &mut Option<(usize, u8)>| {
        if best.map_or(true, |(_, b)| order[type_of(p) as usize] < order[type_of(b) as usize]) {
            *best = Some((s, p));
        }
    };
    for d in 0..10 {
        let a = NEIGHBOR[opp][sq][d];
        if a < 0 {
            continue;
        }
        let a = a as usize;
        let p = board[a];
        if p != 0 {
            if color_of(p) == by && (STEP_MASK[type_of(p) as usize] | SLIDE_MASK[type_of(p) as usize]) & (1 << d) != 0 {
                consider(a, p, &mut best);
            }
            continue;
        }
        if d >= 8 {
            continue;
        }
        let mut s = a;
        loop {
            let n = NEIGHBOR[opp][s][d];
            if n < 0 {
                break;
            }
            s = n as usize;
            let p = board[s];
            if p != 0 {
                if color_of(p) == by && SLIDE_MASK[type_of(p) as usize] & (1 << d) != 0 {
                    consider(s, p, &mut best);
                }
                break;
            }
        }
    }
    best
}

pub fn perft(pos: &mut Position, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let mut list = MoveList::new();
    pos.gen_moves(&mut list, false);
    let mut n = 0;
    for i in 0..list.len {
        if pos.do_move_legal(list.moves[i]) {
            n += perft(pos, depth - 1);
            pos.undo_move();
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_usi_validation_matches_all_legal_moves() {
        let mut pos = Position::startpos();
        let mut rng = 987654321u64;
        let (mut captures, mut drops, mut promotions, mut checks) = (0, 0, 0, 0);
        for _ in 0..1500 {
            let legal = pos.legal_moves();
            let mut candidates = MoveList::new();
            pos.gen_moves(&mut candidates, false);
            let before = (pos.board, pos.hand, pos.king, pos.side, pos.key, pos.history.len());
            if pos.in_check() { checks += 1; }
            for &m in &candidates.moves[..candidates.len] {
                assert_eq!(pos.parse_usi_move(&move_to_usi(m)), legal.contains(&m).then_some(m));
                assert_eq!(before, (pos.board, pos.hand, pos.king, pos.side, pos.key, pos.history.len()));
            }
            assert!(pos.parse_usi_move("5e5e").is_none());
            assert_eq!(before, (pos.board, pos.hand, pos.king, pos.side, pos.key, pos.history.len()));
            if legal.is_empty() {
                pos = Position::startpos();
            } else {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                let m = legal[(rng % legal.len() as u64) as usize];
                if mv_is_drop(m) { drops += 1; }
                else if pos.board[mv_to(m)] != 0 { captures += 1; }
                if mv_is_promo(m) { promotions += 1; }
                pos.do_move(m);
            }
        }
        assert!(captures > 20 && drops > 20 && promotions > 10 && checks > 10);
    }

    #[test]
    fn pseudo_legal_check_matches_generated_moves() {
        let mut pos = Position::startpos();
        let mut rng = 192837465u64;
        for _ in 0..800 {
            let mut list = MoveList::new();
            pos.gen_moves(&mut list, false);
            let gen = &list.moves[..list.len];
            // 盤上の手はすべての移動元・移動先・成りの組み合わせ、駒打ちはすべての駒種・升（駒種 0 と玉も含む）
            for from in 0..81 {
                for to in 0..81 {
                    for promo in [false, true] {
                        let m = make_move(from, to, promo);
                        if m == MOVE_NONE { continue; }
                        assert_eq!(pos.is_pseudo_legal(m), gen.contains(&m), "{}", move_to_usi(m));
                    }
                }
            }
            for pt in 0..=KING {
                for to in 0..81 {
                    let m = make_drop(pt, to);
                    assert_eq!(pos.is_pseudo_legal(m), gen.contains(&m));
                    assert!(!pos.is_pseudo_legal(m | 1 << 14));
                }
            }
            assert!(!pos.is_pseudo_legal(MOVE_NONE));
            let legal = pos.legal_moves();
            if legal.is_empty() {
                pos = Position::startpos();
            } else {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                pos.do_move(legal[(rng % legal.len() as u64) as usize]);
            }
        }
    }
}

#[cfg(test)]
mod declare_tests {
    use super::*;

    #[test]
    fn black_needs_28_points_and_10_pieces() {
        // 敵陣に玉以外 10 枚（竜・馬 各5点、金銀成桂成香 7 枚と歩 1 枚）＝ 18点 ＋ 持ち駒の歩
        let ok = Position::from_sfen("+R+BGGSS+N+N+L/4K3P/9/9/9/9/9/9/4k4 b 10P 1").unwrap();
        assert!(ok.can_declare()); // 28点
        let short = Position::from_sfen("+R+BGGSS+N+N+L/4K3P/9/9/9/9/9/9/4k4 b 9P 1").unwrap();
        assert!(!short.can_declare()); // 27点（先手は 28点が要る）
        let nine = Position::from_sfen("+R+BGGSS+N+N+L/4K4/9/9/9/9/9/9/4k4 b 11P 1").unwrap();
        assert!(!nine.can_declare()); // 点数は足りるが、敵陣の駒が 9 枚
        let checked = Position::from_sfen("+R+BGGSS+N+N+L/4K3P/4g4/9/9/9/9/9/4k4 b 10P 1").unwrap();
        assert!(!checked.can_declare()); // 王手をかけられている
        let third = Position::from_sfen("+R+BGGSS+N+N+L/8P/4K4/9/9/9/9/9/4k4 b 10P 1").unwrap();
        assert!(third.can_declare()); // 3段目も敵陣
        let not_in_camp = Position::from_sfen("+R+BGGSS+N+N+L/8P/9/4K4/9/9/9/9/4k4 b 10P 1").unwrap();
        assert!(!not_in_camp.can_declare()); // 玉が敵陣の外
    }

    #[test]
    fn white_needs_27_points() {
        // 敵陣に 10 枚で 18点 ＋ 持ち駒の歩
        let ok = Position::from_sfen("4K4/9/9/9/9/9/9/p3k4/+l+n+nssgg+b+r w 9p 1").unwrap();
        assert!(ok.can_declare()); // 27点
        let short = Position::from_sfen("4K4/9/9/9/9/9/9/p3k4/+l+n+nssgg+b+r w 8p 1").unwrap();
        assert!(!short.can_declare());
    }
}

#[cfg(test)]
mod tactical_tests {
    use super::*;
    #[test]
    fn checking_move_matches_play_and_restores_position() {
        let mut p = Position::startpos();
        let mut rng = 123456789u64;
        let mut drops = 0;
        let mut promotions = 0;
        for _ in 0..300 {
            let moves = p.legal_moves();
            let sfen = (p.board, p.hand, p.side, p.king, p.key);
            let hash = p.key;
            let hands = p.hand;
            for &m in &moves {
                let check = p.gives_check(m);
                assert_eq!((p.board, p.hand, p.side, p.king, p.key), sfen);
                assert_eq!(p.key, hash);
                assert_eq!(p.hand, hands);
                p.do_move(m);
                assert_eq!(check, p.in_check());
                p.undo_move();
                if mv_is_drop(m) { drops += 1; }
                if mv_is_promo(m) { promotions += 1; }
            }
            if moves.is_empty() { p = Position::startpos(); continue; }
            rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17;
            p.do_move(moves[rng as usize % moves.len()]);
        }
        assert!(drops > 10 && promotions > 10);
    }
    #[test]
    fn mate_in_one_checks_all_replies_and_rejects_pawn_drop_mate() {
        let mut p = Position::from_sfen("3pkp3/9/4G4/9/9/9/9/9/4K4 b R 1").unwrap();
        let original = (p.board, p.hand, p.side, p.king, p.key);
        let key = p.key;
        let m = p.mate_in_one().expect("rook mate");
        assert_eq!((p.board, p.hand, p.side, p.king, p.key), original);
        assert_eq!(p.key, key);
        assert!(p.do_move_legal(m));
        assert!(p.in_check());
        assert!(p.legal_moves().is_empty());
        p.undo_move();
        let mut pawn = Position::from_sfen("3pkp3/9/4G4/9/9/9/9/9/4K4 b P 1").unwrap();
        assert!(pawn.parse_usi_move("P*5b").is_none());
        assert!(pawn.mate_in_one().is_none());
        let mut escape = Position::from_sfen("4k4/9/9/9/9/9/9/9/4K4 b R 1").unwrap();
        assert!(escape.mate_in_one().is_none());
    }

    #[test]
    fn fast_mate_in_one_matches_slow_version() {
        // ランダムに進めた局面と、その局面から王手を1つ指した後の局面（逃げ道を調べる側の当たりが増える）で比べる
        let mut pos = Position::startpos();
        let mut rng = 987654321u64;
        let mut next = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let (mut mates, mut checked) = (0, 0);
        for _ in 0..20000 {
            let original = (pos.board, pos.hand, pos.side, pos.king, pos.key);
            let fast = pos.mate_in_one();
            assert_eq!((pos.board, pos.hand, pos.side, pos.king, pos.key), original);
            assert_eq!(fast, pos.mate_in_one_slow(), "{}", pos.display());
            checked += 1;
            if fast.is_some() { mates += 1; }
            let legal = pos.legal_moves();
            if legal.is_empty() || pos.history.len() > 300 {
                pos = Position::startpos();
                continue;
            }
            // 駒の取り合いが進んで持ち駒が増えるよう、取る手を選びやすくする
            let caps: Vec<Move> = legal.iter().copied().filter(|&m| !mv_is_drop(m) && pos.board[mv_to(m)] != 0).collect();
            let m = if !caps.is_empty() && next(3) != 0 { caps[next(caps.len())] } else { legal[next(legal.len())] };
            pos.do_move(m);
        }
        assert!(checked == 20000 && mates > 200, "mates {}", mates);
    }
}

/// 実験 速さ4 V17：印が盤と合っていて、印による利きの判定が前の判定とすべての升で一致する
#[cfg(all(test, feature = "v_bb"))]
mod bb_tests {
    use super::*;
    #[test]
    fn bitboards_follow_board_and_attacks_match() {
        let mut rng = 246813579u64;
        let mut next = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let mut pos = Position::startpos();
        let mut ply = 0;
        for _ in 0..6000 {
            let mut fresh = pos.clone();
            fresh.rebuild_bb();
            assert!(fresh.bb == pos.bb && fresh.occ == pos.occ);
            for sq in 0..81 {
                for by in 0..2 {
                    assert_eq!(pos.attacked_bb(sq, by), pos.attacked_slow(sq, by));
                }
            }
            // 盤を一時的に書き換える判定の後も、印が元に戻っている
            let mut list = MoveList::new();
            pos.gen_moves(&mut list, false);
            for &m in &list.moves[..list.len] {
                for with_hand in [false, true] {
                    assert_eq!(pos.see_impl_bb(m, with_hand), pos.see_impl_slow(m, with_hand), "{}", move_to_usi(m));
                }
                let _ = pos.gives_check(m);
                if !pos.in_check() && !mv_is_drop(m) && pos.board[mv_to(m)] == 0 { let _ = pos.is_legal_quiet(m); }
            }
            let _ = pos.mate_in_one();
            assert!(fresh.bb == pos.bb && fresh.occ == pos.occ);
            // 印を使わない局面（bb が空）で作った手と、順番まで同じ
            let mut plain = pos.clone();
            plain.bb = [[0; 15]; 2];
            plain.occ = 0;
            let mut slow = MoveList::new();
            for from in 0..81 {
                let p = plain.board[from];
                if p != 0 && color_of(p) == plain.side {
                    plain.gen_piece_moves(&mut slow, plain.side, from, type_of(p), false);
                }
            }
            let n_board = slow.len;
            for cap in [false, true] {
                let mut fast = MoveList::new();
                pos.gen_moves(&mut fast, cap);
                let mut want = MoveList::new();
                for from in 0..81 {
                    let p = plain.board[from];
                    if p != 0 && color_of(p) == plain.side {
                        plain.gen_piece_moves(&mut want, plain.side, from, type_of(p), cap);
                    }
                }
                if !cap {
                    let us = plain.side;
                    let mut pawn_files = 0u16;
                    let own_pawn = make_piece(us, PAWN);
                    for f in 0..9 {
                        if (0..9).any(|r| plain.board[f * 9 + r] == own_pawn) { pawn_files |= 1 << f; }
                    }
                    for pt in PAWN..=GOLD {
                        if plain.hand[us][pt as usize] == 0 { continue; }
                        for to in 0..81 {
                            if plain.board[to] != 0 { continue; }
                            let rr = rel_rank(us, to % 9);
                            let ok = match pt { PAWN => rr != 0 && pawn_files & (1 << (to / 9)) == 0, LANCE => rr != 0, KNIGHT => rr > 1, _ => true };
                            if ok { want.push(make_drop(pt, to)); }
                        }
                    }
                }
                assert_eq!(&fast.moves[..fast.len], &want.moves[..want.len]);
            }
            assert!(n_board <= list.len);
            let legal = pos.legal_moves();
            if legal.is_empty() || ply > 250 {
                pos = Position::startpos();
                ply = 0;
                continue;
            }
            let caps: Vec<Move> = legal.iter().copied().filter(|&m| !mv_is_drop(m) && pos.board[mv_to(m)] != 0).collect();
            let m = if !caps.is_empty() && next(3) != 0 { caps[next(caps.len())] } else { legal[next(legal.len())] };
            pos.do_move(m);
            ply += 1;
        }
    }
}

#[cfg(test)]
mod exchange_tests {
    use super::*;
    #[test]
    fn captures_account_for_demoted_hand_value() {
        for pt in PAWN..=DRAGON {
            if pt == KING { continue; }
            assert_eq!(CAPTURE_VALUE[pt as usize],
                crate::eval::PIECE_VALUE[pt as usize] +
                crate::eval::HAND_VALUE[unpromote(pt) as usize]);
        }
        let mut p = Position::from_sfen("k8/5s3/4g4/4+P4/9/9/9/9/8K b - 1").unwrap();
        let m = p.parse_usi_move("5d5c").unwrap();
        assert_eq!(p.see(m), 0);
        assert_eq!(p.see_with_hand(m), 500);
        let mut p = Position::from_sfen("k8/5s3/4+p4/4G4/9/9/9/9/8K b - 1").unwrap();
        let m = p.parse_usi_move("5d5c").unwrap();
        assert_eq!(p.see(m), 0);
        assert_eq!(p.see_with_hand(m), -500);
    }

    /// 実験 速さ4 V14：線を使い回す SEE と見積もりで決める see_ge が、前の SEE とすべての手で一致する
    #[test]
    fn fast_see_matches_slow() {
        for sq in 0..81 {
            for d in 0..8 {
                assert_eq!(NEIGHBOR[WHITE][sq][d], NEIGHBOR[BLACK][sq][7 - d]);
            }
        }
        let mut rng = 1122334455u64;
        let mut next = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let mut pos = Position::startpos();
        let (mut checked, mut exchanges) = (0, 0);
        for _ in 0..4000 {
            let mut list = MoveList::new();
            pos.gen_moves(&mut list, false);
            for &m in &list.moves[..list.len] {
                for with_hand in [false, true] {
                    let slow = pos.see_impl_slow(m, with_hand);
                    assert_eq!(pos.see_impl_ray(m, with_hand), slow, "{} 手目 {}", pos.history.len(), move_to_usi(m));
                    for t in [-2000, -500, -218, -42, -1, 0, 1, 100, 500] {
                        assert_eq!(pos.see_ge(m, t, with_hand), slow >= t);
                    }
                    checked += 1;
                    if slow != 0 && pos.board[mv_to(m)] != 0 { exchanges += 1; }
                }
            }
            let legal = pos.legal_moves();
            if legal.is_empty() || pos.history.len() > 300 {
                pos = Position::startpos();
                continue;
            }
            // 取り合いが起きやすいよう、取る手を選びやすくする
            let caps: Vec<Move> = legal.iter().copied().filter(|&m| !mv_is_drop(m) && pos.board[mv_to(m)] != 0).collect();
            let m = if !caps.is_empty() && next(3) != 0 { caps[next(caps.len())] } else { legal[next(legal.len())] };
            pos.do_move(m);
        }
        assert!(checked > 100_000 && exchanges > 10_000, "{} {}", checked, exchanges);
    }
}

