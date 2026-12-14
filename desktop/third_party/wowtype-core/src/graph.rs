//! 音节图：把输入串切成所有合法音节序列（DAG）。
//!
//! 每条边消耗一个音节（全拼）或一个首字母（简拼）。隔音符产生的强制边界
//! 会禁止跨过该位置的边；儿化边会消耗掉尾部的 r，并把音节标记为儿化。

use crate::syllable::{
    is_jianpin_letter, jianpin_digraph, parse, ParsedInput, Syllable, SyllableQuery,
    MAX_SYLLABLE_LEN,
};

/// 建图模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphMode {
    /// 只允许完整音节。
    Full,
    /// 只允许每个音节取首字母。
    Jianpin,
    /// 同时允许两种边（会产生较多路径，默认不用于 Engine）。
    Mixed,
}

/// 建图选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphOptions {
    pub mode: GraphMode,
    pub allow_erhua: bool,
    /// 是否加纠错边（按错相邻键、两键按反、多按/漏按一个键）。只对全拼生效。
    pub typo: bool,
    /// 是否给尾部没打完的音节加补全边（nih -> ni + hao）。只对全拼生效。
    pub completion: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            mode: GraphMode::Full,
            allow_erhua: true,
            typo: false,
            completion: false,
        }
    }
}

/// 手机触屏空间概率邻键的「近边界歧义」代价阈值（单位 1/1000）：
/// 触点非常贴近两键交界时（<= 2.2），该邻键不标记为离散错键，而是带连续空间代价直接与主按键共同竞逐。
pub const SPATIAL_AMBIGUOUS_MAX_MILLI: u16 = 2_200;

/// 纠错边的类型，决定对应的分级扣分。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypoKind {
    None,
    /// 手机触屏空间概率邻键（按真实触点距离给连续代价，单位 1/1000，例如 1500 = 1.5）。
    Spatial(u16),
    /// 相邻两键按反（音节内/跨音节：meiyuo / zhnog / nhiao / rugou）或高频习惯错拼（jve -> jue）。
    Swap,
    /// 同键连击多按（haoo / zhongg）。
    DoubleTap,
    /// 同排左右紧邻替换（e/r、i/o、n/m、a/s 等）。
    SameRowNeighbor,
    /// 其余离散纠错（上下排斜邻替换、相邻多按、音节中间漏按）。
    Standard,
}

/// 一条边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub start: usize,
    pub end: usize,
    pub kind: EdgeKind,
    /// 这条边是纠错得来的（与实际按键差一处）。
    pub typo: bool,
    /// 纠错是「两键按反」（ie / ei、uo / ou），比按错一个键少罚，见 BeamConfig::swap_discount。
    pub swap: bool,
    /// 分级纠错类别（含手机端触屏空间代价）。
    pub typo_kind: TypoKind,
    /// 补全边：音节比实际输入多出的字母数（0 表示不是补全）。
    pub completion: u8,
}

/// 边的类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Full {
        syllable: Syllable,
        erhua: bool,
    },
    Jianpin {
        letter: u8,
    },
    /// 跨音节的两键按反（nhiao -> ni hao）：一条边消耗两个音节。
    Pair {
        first: Syllable,
        second: Syllable,
    },
}

impl Edge {
    /// 第一个音节的查询（Pair 边还有第二个，见 push_queries）。
    pub fn query(&self) -> SyllableQuery {
        match self.kind {
            EdgeKind::Full { syllable, erhua } => SyllableQuery::Full {
                id: syllable.id,
                erhua,
            },
            EdgeKind::Jianpin { letter } => SyllableQuery::Jianpin { letter },
            EdgeKind::Pair { first, .. } => SyllableQuery::Full {
                id: first.id,
                erhua: false,
            },
        }
    }

    /// 把这条边的所有音节查询追加到 out。
    pub fn push_queries(&self, out: &mut Vec<SyllableQuery>) {
        out.push(self.query());
        if let EdgeKind::Pair { second, .. } = self.kind {
            out.push(SyllableQuery::Full {
                id: second.id,
                erhua: false,
            });
        }
    }

    pub fn is_jianpin(&self) -> bool {
        matches!(self.kind, EdgeKind::Jianpin { .. })
    }

    /// 供日志/未知词兜底使用的文本。
    pub fn display(&self) -> String {
        let mut queries = Vec::with_capacity(2);
        self.push_queries(&mut queries);
        queries
            .into_iter()
            .map(SyllableQuery::display)
            .collect::<Vec<_>>()
            .join("")
    }

    pub fn syllable_count(&self) -> usize {
        match self.kind {
            EdgeKind::Pair { .. } => 2,
            _ => 1,
        }
    }

    /// 这条边附带的纠错/空间偏移代价（非负）。
    pub fn typo_penalty(&self, base_typo_cost: f64, swap_discount: f64) -> f64 {
        match self.typo_kind {
            TypoKind::None => 0.0,
            TypoKind::Spatial(milli) => f64::from(milli) / 1000.0,
            TypoKind::Swap => (base_typo_cost - swap_discount).max(1.0),
            TypoKind::DoubleTap => (base_typo_cost - swap_discount).max(1.0),
            TypoKind::SameRowNeighbor => (base_typo_cost - 0.8).max(1.0),
            TypoKind::Standard => base_typo_cost,
        }
    }
}

/// 音节图。
#[derive(Clone, Debug)]
pub struct SyllableGraph {
    input: ParsedInput,
    edges: Vec<Vec<Edge>>,
    mode: GraphMode,
}

impl SyllableGraph {
    /// 从输入串直接建图。
    pub fn from_str(
        input: &str,
        options: GraphOptions,
    ) -> Result<Self, crate::syllable::ParseError> {
        let parsed = parse(input)?;
        Ok(Self::build(&parsed, options))
    }

    /// 用已解析的输入建图。
    pub fn build(input: &ParsedInput, options: GraphOptions) -> Self {
        Self::build_with_spatial(input, options, &[])
    }

    /// 用已解析的输入 + 可选的手机触屏空间备选键列表建图。
    ///
    /// `spatial` 与 `input.letters` 等长时，每个位置给出按触点距离算出的最多若干 `(邻键小写字母, 代价千分比)`。
    pub fn build_with_spatial(
        input: &ParsedInput,
        options: GraphOptions,
        spatial: &[Vec<(u8, u16)>],
    ) -> Self {
        let n = input.len();
        let mut edges = vec![Vec::new(); n + 1];

        if matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_full_edges(input, options.allow_erhua, &mut edges);
            if !spatial.is_empty() && spatial.len() == n {
                build_spatial_edges(input, spatial, &mut edges);
            }
        }
        if matches!(options.mode, GraphMode::Jianpin | GraphMode::Mixed) {
            build_jianpin_edges(input, &mut edges);
        }
        if options.typo && matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_typo_edges(input, &mut edges);
        }
        if options.completion && matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_completion_edges(input, &mut edges);
        }

        Self {
            input: input.clone(),
            edges,
            mode: options.mode,
        }
    }

    /// 双拼解码已经确定了每段的边界。只有没凑齐一对键的末段允许补全。
    pub(crate) fn from_shuangpin(pinyin: &str, pairs: usize) -> Self {
        let mut input = ParsedInput {
            letters: Vec::with_capacity(pinyin.len()),
            forced_boundaries: Vec::new(),
            erhua_at: Vec::new(),
        };
        for syllable in pinyin.split('\'') {
            if !input.letters.is_empty() {
                input.forced_boundaries.push(input.len());
            }
            input.letters.extend_from_slice(syllable.as_bytes());
        }
        let mut edges = vec![Vec::new(); input.len() + 1];
        let mut start = 0;
        for (i, end) in input
            .forced_boundaries
            .iter()
            .copied()
            .chain(std::iter::once(input.len()))
            .enumerate()
        {
            if let Some(syllable) = syllable_of(&input.letters[start..end]) {
                add_edge(&mut edges, full_edge(start, end, syllable, false));
            }
            if i == pairs {
                add_completion_edges(&input, start, &mut edges);
            }
            start = end;
        }
        Self {
            input,
            edges,
            mode: GraphMode::Full,
        }
    }

    /// 由外部（如 T9 九宫格）直接构造音节图。
    pub(crate) fn from_parts(input: ParsedInput, edges: Vec<Vec<Edge>>, mode: GraphMode) -> Self {
        Self { input, edges, mode }
    }

    /// 输入长度（节点数 = len + 1）。
    pub fn len(&self) -> usize {
        self.input.len()
    }

    pub fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    pub fn mode(&self) -> GraphMode {
        self.mode
    }

    pub fn input(&self) -> &ParsedInput {
        &self.input
    }

    pub fn edges_from(&self, pos: usize) -> &[Edge] {
        self.edges.get(pos).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 是否存在从 0 到 n 的完整路径。
    pub fn has_complete_path(&self) -> bool {
        self.has_path(|_| true)
    }

    /// 不靠纠错边与触屏空间边能否走完（补全可以）。
    pub fn has_path_without_typo(&self) -> bool {
        self.has_path(|e| !e.typo && e.typo_kind == TypoKind::None)
    }

    /// 不靠纠错边、触屏空间边、补全边能否走完。
    pub fn has_exact_path(&self) -> bool {
        self.has_path(|e| !e.typo && e.typo_kind == TypoKind::None && e.completion == 0)
    }

    /// 不靠纠错边、触屏空间边，也不把句中的 r 当儿化能否走完；`exact` 时补全边也不算。
    ///
    /// `shurf`、`shurfa` 里的 r 多半是「入」的声母：只有把它当儿化（shur）才走得通时，
    /// 全拼图看着能「解释」整串，其实简拼那条路（shu r f -> 输入法）也得试（#330）。
    /// 末尾的 r（huar、wanr）和隔音符写出来的儿化（hua'r）照旧算。
    pub fn has_path_without_medial_erhua(&self, exact: bool) -> bool {
        let n = self.input.len();
        let letters = &self.input.letters;
        self.has_path(|e| {
            let medial_erhua = matches!(e.kind, EdgeKind::Full { erhua: true, .. })
                && e.end < n
                && letters.get(e.end - 1) == Some(&b'r');
            !e.typo
                && e.typo_kind == TypoKind::None
                && !medial_erhua
                && (!exact || e.completion == 0)
        })
    }

    fn has_path(&self, allow: impl Fn(&Edge) -> bool) -> bool {
        let n = self.input.len();
        if n == 0 {
            return true;
        }
        let mut reachable = vec![false; n + 1];
        reachable[n] = true;
        for pos in (0..n).rev() {
            reachable[pos] = self.edges[pos].iter().any(|e| allow(e) && reachable[e.end]);
        }
        reachable[0]
    }

    /// 枚举全部完整切分（最多 limit 条，避免歧义输入爆炸）。
    pub fn segmentations(&self, limit: usize) -> Vec<Vec<Edge>> {
        let mut out = Vec::new();
        if limit == 0 || !self.has_complete_path() {
            return out;
        }
        let mut path = Vec::new();
        self.dfs(0, &mut path, &mut out, limit);
        out
    }

    fn dfs(&self, pos: usize, path: &mut Vec<Edge>, out: &mut Vec<Vec<Edge>>, limit: usize) {
        if out.len() >= limit {
            return;
        }
        if pos == self.input.len() {
            out.push(path.clone());
            return;
        }
        for edge in self.edges_from(pos) {
            path.push(*edge);
            self.dfs(edge.end, path, out, limit);
            path.pop();
            if out.len() >= limit {
                return;
            }
        }
    }
}

fn add_edge(edges: &mut [Vec<Edge>], edge: Edge) {
    let bucket = &mut edges[edge.start];
    // 同一段、同一个音节只留一条：精确边优先；同为纠错/空间边时保留代价更低的那条
    if let Some(e) = bucket
        .iter_mut()
        .find(|e| e.end == edge.end && e.kind == edge.kind)
    {
        if !e.typo && e.typo_kind == TypoKind::None {
            return;
        }
        let cur_cost = e.typo_penalty(8.0, 1.5);
        let new_cost = edge.typo_penalty(8.0, 1.5);
        if (!edge.typo && e.typo) || (edge.typo == e.typo && new_cost < cur_cost) {
            let keep_swap = e.swap || edge.swap;
            *e = edge;
            e.swap = keep_swap;
        } else if e.typo && edge.typo && edge.swap {
            e.swap = true;
            if new_cost < cur_cost {
                e.typo_kind = edge.typo_kind;
            }
        }
    } else {
        bucket.push(edge);
    }
}

fn full_edge(start: usize, end: usize, syllable: Syllable, erhua: bool) -> Edge {
    Edge {
        start,
        end,
        kind: EdgeKind::Full { syllable, erhua },
        typo: false,
        swap: false,
        typo_kind: TypoKind::None,
        completion: 0,
    }
}

/// 补全边：尾部 [start, n) 是某些音节的真前缀时，连一条到终点的边。
///
/// 一次搜索就覆盖所有补全，不必像以前那样对每个补全串各跑一遍。
fn build_completion_edges(input: &ParsedInput, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    for start in n.saturating_sub(MAX_SYLLABLE_LEN - 1)..n {
        if !input.forced_between(start, n) {
            add_completion_edges(input, start, edges);
        }
    }
}

fn add_completion_edges(input: &ParsedInput, start: usize, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    let tail = &input.letters[start..n];
    for text in crate::syllable::SYLLABLES {
        let bytes = text.as_bytes();
        if bytes.len() > tail.len() && bytes.starts_with(tail) {
            if let Some(syllable) = syllable_of(bytes) {
                let mut edge = full_edge(start, n, syllable, false);
                edge.completion = (bytes.len() - tail.len()) as u8;
                add_edge(edges, edge);
            }
        }
    }
}

/// QWERTY 键盘上的相邻键（同排左右 + 上下排斜邻）。
pub fn keyboard_neighbors(letter: u8) -> &'static [u8] {
    match letter {
        b'q' => b"wa",
        b'w' => b"qesa",
        b'e' => b"wrds",
        b'r' => b"etfd",
        b't' => b"rygf",
        b'y' => b"tuhg",
        b'u' => b"yijh",
        b'i' => b"uokj",
        b'o' => b"iplk",
        b'p' => b"ol",
        b'a' => b"sqwz",
        b's' => b"adwezx",
        b'd' => b"sferxc",
        b'f' => b"dgrtcv",
        b'g' => b"fhtyvb",
        b'h' => b"gjyubn",
        b'j' => b"hkuinm",
        b'k' => b"jliom",
        b'l' => b"kop",
        b'z' => b"xas",
        b'x' => b"zcsd",
        b'c' => b"xvdf",
        b'v' => b"cbfg",
        b'b' => b"vngh",
        b'n' => b"bmhj",
        b'm' => b"njk",
        _ => b"",
    }
}

fn is_neighbor(a: u8, b: u8) -> bool {
    keyboard_neighbors(a).contains(&b)
}

fn is_same_row_neighbor(a: u8, b: u8) -> bool {
    const ROWS: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
    ROWS.iter()
        .any(|row| row.windows(2).any(|w| (w[0] == a && w[1] == b) || (w[0] == b && w[1] == a)))
}

fn syllable_of(bytes: &[u8]) -> Option<Syllable> {
    crate::syllable::syllable_from_bytes(bytes)
}

/// 手机触屏空间概率边（参考 Mozc ProbableKeyEvent 与 HeliBoard ProximityInfo）：
/// 用真实触点距离给出的邻键代价建边，紧邻键边界的触点直接与主按键公平竞逐，较远的降级为轻量纠错边。
fn build_spatial_edges(
    input: &ParsedInput,
    spatial: &[Vec<(u8, u16)>],
    edges: &mut [Vec<Edge>],
) {
    let n = input.len();
    let letters = &input.letters;
    let mut buf: Vec<u8> = Vec::with_capacity(MAX_SYLLABLE_LEN);
    for start in 0..n {
        let max_end = (start + MAX_SYLLABLE_LEN).min(n);
        for end in (start + 1)..=max_end {
            if input.forced_between(start, end) {
                continue;
            }
            let text = &letters[start..end];
            let len = text.len();
            // 1. 单位置空间邻键替换
            for i in 0..len {
                for &(alt_c, cost_milli) in &spatial[start + i] {
                    if alt_c == text[i] || cost_milli == 0 {
                        continue;
                    }
                    buf.clear();
                    buf.extend_from_slice(text);
                    buf[i] = alt_c;
                    if let Some(s) = syllable_of(&buf) {
                        let near_border = cost_milli <= SPATIAL_AMBIGUOUS_MAX_MILLI;
                        add_edge(
                            edges,
                            Edge {
                                start,
                                end,
                                kind: EdgeKind::Full {
                                    syllable: s,
                                    erhua: false,
                                },
                                typo: !near_border,
                                swap: false,
                                typo_kind: TypoKind::Spatial(cost_milli),
                                completion: 0,
                            },
                        );
                    }
                }
            }
            // 2. 同音节内双近边界触控（两处都落在键界附近，合并总代价 <= 4.5）
            if len >= 2 {
                for i in 0..len {
                    for &(c1, m1) in &spatial[start + i] {
                        if c1 == text[i] || m1 == 0 || m1 > SPATIAL_AMBIGUOUS_MAX_MILLI {
                            continue;
                        }
                        for j in (i + 1)..len {
                            for &(c2, m2) in &spatial[start + j] {
                                if c2 == text[j] || m2 == 0 || m2 > SPATIAL_AMBIGUOUS_MAX_MILLI {
                                    continue;
                                }
                                let sum = m1.saturating_add(m2);
                                if sum > 4_500 {
                                    continue;
                                }
                                buf.clear();
                                buf.extend_from_slice(text);
                                buf[i] = c1;
                                buf[j] = c2;
                                if let Some(s) = syllable_of(&buf) {
                                    add_edge(
                                        edges,
                                        Edge {
                                            start,
                                            end,
                                            kind: EdgeKind::Full {
                                                syllable: s,
                                                erhua: false,
                                            },
                                            typo: true,
                                            swap: false,
                                            typo_kind: TypoKind::Spatial(sum),
                                            completion: 0,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 纠错边：每条边只纠一处，按错因分级扣分。
///
/// - 替换：同排左右紧邻（SameRowNeighbor）比上下排斜邻（Standard）惩罚更轻
/// - 对调：音节内/跨音节相邻两键按反（Swap：meiyuo / zhnog / nhiao / rugou）
/// - 高频中文习惯错拼：j/q/x/y 后误打 v 代 u（jve/xve/qve/yve/jvn/qvn/xvn/yvn，按 Swap 档处理）
/// - 多按：同键连击（DoubleTap：haoo）惩罚轻于相邻误碰（Standard：haio）
/// - 漏按：音节中间补一个字母（Standard：zhng -> zhong）
fn build_typo_edges(input: &ParsedInput, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    let letters = &input.letters;
    let mut buf: Vec<u8> = Vec::with_capacity(MAX_SYLLABLE_LEN + 1);
    let add = |edges: &mut [Vec<Edge>],
               start: usize,
               end: usize,
               syllable: Syllable,
               kind: TypoKind,
               swap: bool| {
        let mut edge = full_edge(start, end, syllable, false);
        edge.typo = true;
        edge.swap = swap;
        edge.typo_kind = kind;
        add_edge(edges, edge);
    };

    for start in 0..n {
        let max_end = (start + MAX_SYLLABLE_LEN + 1).min(n);
        for end in (start + 1)..=max_end {
            if input.forced_between(start, end) {
                continue;
            }
            let text = &letters[start..end];
            let len = text.len();

            if len <= MAX_SYLLABLE_LEN {
                // 高频中文拼写习惯：j/q/x/y 后用 v 代替 u（jve/xve/qve/yve/jv/qv/xv/yv/jvn 等）
                if len >= 2
                    && matches!(text[0], b'j' | b'q' | b'x' | b'y')
                    && text[1] == b'v'
                {
                    buf.clear();
                    buf.extend_from_slice(text);
                    buf[1] = b'u';
                    if let Some(s) = syllable_of(&buf) {
                        add(edges, start, end, s, TypoKind::Swap, true);
                    }
                }
                // 替换（区分同排左右紧邻与上下排斜邻）
                for i in 0..len {
                    for &c in keyboard_neighbors(text[i]) {
                        buf.clear();
                        buf.extend_from_slice(text);
                        buf[i] = c;
                        if let Some(s) = syllable_of(&buf) {
                            let kind = if is_same_row_neighbor(text[i], c) {
                                TypoKind::SameRowNeighbor
                            } else {
                                TypoKind::Standard
                            };
                            add(edges, start, end, s, kind, false);
                        }
                    }
                }
                // 音节内对调
                for i in 0..len.saturating_sub(1) {
                    if text[i] == text[i + 1] {
                        continue;
                    }
                    buf.clear();
                    buf.extend_from_slice(text);
                    buf.swap(i, i + 1);
                    if let Some(s) = syllable_of(&buf) {
                        add(edges, start, end, s, TypoKind::Swap, true);
                    }
                }
            }

            // 多按一个键：区分同键连击（haoo / zhongg）与相邻误碰（haio）
            if len >= 2 {
                for i in 0..len {
                    let c = text[i];
                    let left = (i > 0).then(|| text[i - 1]);
                    let right = (i + 1 < len).then(|| text[i + 1]);
                    let same_repeat = [left, right].into_iter().flatten().any(|o| o == c);
                    let neighbor_stray =
                        !same_repeat && [left, right].into_iter().flatten().any(|o| is_neighbor(o, c));
                    if !same_repeat && !neighbor_stray {
                        continue;
                    }
                    buf.clear();
                    buf.extend_from_slice(&text[..i]);
                    buf.extend_from_slice(&text[i + 1..]);
                    if let Some(s) = syllable_of(&buf) {
                        let kind = if same_repeat {
                            TypoKind::DoubleTap
                        } else {
                            TypoKind::Standard
                        };
                        add(edges, start, end, s, kind, false);
                    }
                }
            }

            // 漏按一个键：只补在音节中间（末尾漏的交给补全，开头漏的歧义太大）
            if (2..MAX_SYLLABLE_LEN).contains(&len) {
                for i in 1..len {
                    for c in b'a'..=b'z' {
                        buf.clear();
                        buf.extend_from_slice(&text[..i]);
                        buf.push(c);
                        buf.extend_from_slice(&text[i..]);
                        if let Some(s) = syllable_of(&buf) {
                            add(edges, start, end, s, TypoKind::Standard, false);
                        }
                    }
                }
            }
        }
    }

    // 跨音节对调：交换 k 与 k+1 后，在两者之间切开得到两个音节
    for k in 0..n.saturating_sub(1) {
        if letters[k] == letters[k + 1] || input.forced_between(k, k + 2) {
            continue;
        }
        let mut swapped = letters.clone();
        swapped.swap(k, k + 1);
        let a_min = (k + 1).saturating_sub(MAX_SYLLABLE_LEN);
        for a in a_min..=k {
            if input.forced_between(a, k + 1) {
                continue;
            }
            let Some(first) = syllable_of(&swapped[a..=k]) else {
                continue;
            };
            let b_max = (k + 1 + MAX_SYLLABLE_LEN).min(n);
            for b in (k + 2)..=b_max {
                if input.forced_between(k + 1, b) {
                    continue;
                }
                if let Some(second) = syllable_of(&swapped[k + 1..b]) {
                    add_edge(
                        edges,
                        Edge {
                            start: a,
                            end: b,
                            kind: EdgeKind::Pair { first, second },
                            typo: true,
                            swap: true,
                            typo_kind: TypoKind::Swap,
                            completion: 0,
                        },
                    );
                }
            }
        }
    }
}

fn build_full_edges(input: &ParsedInput, allow_erhua: bool, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    for start in 0..n {
        let max_end = (start + MAX_SYLLABLE_LEN).min(n);
        for end in (start + 1)..=max_end {
            if input.forced_between(start, end) {
                continue;
            }
            // parse 保证是 ASCII，这里可以安全地做字节切片。
            let text = std::str::from_utf8(&input.letters[start..end]).expect("ASCII 输入");
            if let Some(syllable) = syllable_of(text.as_bytes()) {
                add_edge(edges, full_edge(start, end, syllable, false));
                if input.has_erhua(end) {
                    add_edge(edges, full_edge(start, end, syllable, true));
                }
            }

            // 尾部 r 儿化：huar -> hua + 儿化。er 本身是独立音节，不当作 e 的儿化。
            if allow_erhua && text.len() > 1 && text.ends_with('r') && text != "er" {
                let stem = &text[..text.len() - 1];
                if let Some(syllable) = syllable_of(stem.as_bytes()) {
                    add_edge(edges, full_edge(start, end, syllable, true));
                }
            }
        }
    }
}

/// 用隔音符单独隔出来的两字母声母（`zh'g` 的 zh、`g'sh` 的 sh）：只当一个声母，不再拆成 z、h 两个简拼。
/// 双拼的简拼一个键翻成一段（自然码 `vg` -> `zh'g`），拆开就成了三个音节。没有隔音符的 `zh` 照旧两种都算。
fn isolated_digraph(input: &ParsedInput, pos: usize) -> bool {
    let letters = &input.letters;
    let end = pos + 2;
    if end > letters.len() || jianpin_digraph(letters[pos], letters[pos + 1]).is_none() {
        return false;
    }
    let forced = |p: usize| input.forced_boundaries.contains(&p);
    (pos == 0 || forced(pos))
        && (end == letters.len() || forced(end))
        && (forced(pos) || forced(end))
}

fn build_jianpin_edges(input: &ParsedInput, edges: &mut [Vec<Edge>]) {
    for (pos, &letter) in input.letters.iter().enumerate() {
        // zh/ch/sh 也可以只打声母：zhch -> 支持（z h 拆开的那条路照样保留）
        if let Some(&next) = input.letters.get(pos + 1) {
            if let Some(digraph) = jianpin_digraph(letter, next) {
                if !input.forced_between(pos, pos + 2) {
                    add_edge(
                        edges,
                        Edge {
                            start: pos,
                            end: pos + 2,
                            kind: EdgeKind::Jianpin { letter: digraph },
                            typo: false,
                            swap: false,
                            typo_kind: TypoKind::None,
                            completion: 0,
                        },
                    );
                }
            }
        }
        let in_digraph =
            isolated_digraph(input, pos) || (pos > 0 && isolated_digraph(input, pos - 1));
        if is_jianpin_letter(letter) && !in_digraph {
            add_edge(
                edges,
                Edge {
                    start: pos,
                    end: pos + 1,
                    kind: EdgeKind::Jianpin { letter },
                    typo: false,
                    swap: false,
                    typo_kind: TypoKind::None,
                    completion: 0,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(text: &str, mode: GraphMode) -> SyllableGraph {
        let parsed = parse(text).unwrap();
        SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        )
    }

    fn texts(path: &[Edge]) -> Vec<String> {
        path.iter().map(Edge::display).collect()
    }

    #[test]
    fn xian_has_two_segmentations() {
        let g = graph("xian", GraphMode::Full);
        let segs = g.segmentations(16);
        assert_eq!(
            segs.len(),
            2,
            "xian 应有 xian 与 xi+an 两种切分: {:?}",
            segs
        );
        assert!(segs.iter().any(|p| texts(p) == vec!["xian"]));
        assert!(segs.iter().any(|p| texts(p) == vec!["xi", "an"]));
    }

    #[test]
    fn apostrophe_forces_xi_an() {
        let g = graph("xi'an", GraphMode::Full);
        let segs = g.segmentations(16);
        assert_eq!(segs.len(), 1);
        assert_eq!(texts(&segs[0]), vec!["xi", "an"]);
    }

    #[test]
    fn jianpin_zg() {
        let g = graph("zg", GraphMode::Jianpin);
        assert!(g.has_complete_path());
        let segs = g.segmentations(8);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].len(), 2);
        assert_eq!(segs[0][0].query(), SyllableQuery::Jianpin { letter: b'z' });
        assert_eq!(segs[0][1].query(), SyllableQuery::Jianpin { letter: b'g' });
    }

    #[test]
    fn jianpin_digraph_initials() {
        // zh 既可以是一个声母，也可以是 z、h 两个
        let g = graph("zhch", GraphMode::Jianpin);
        let segs = g.segmentations(16);
        let zh_ch = vec![
            SyllableQuery::Jianpin { letter: b'Z' },
            SyllableQuery::Jianpin { letter: b'C' },
        ];
        assert!(segs
            .iter()
            .any(|p| p.iter().map(|e| e.query()).collect::<Vec<_>>() == zh_ch));
        assert!(segs.iter().any(|p| p.len() == 4));
        // 隔音符隔开就不算 zh
        let g = graph("z'h", GraphMode::Jianpin);
        assert!(g.segmentations(8).iter().all(|p| p.len() == 2));
        // 隔音符单独隔出来的 zh 只当一个声母（双拼的简拼 vg -> zh'g）
        let g = graph("zh'g", GraphMode::Jianpin);
        let segs = g.segmentations(8);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0][0].query(), SyllableQuery::Jianpin { letter: b'Z' });
        let g = graph("g'sh'm", GraphMode::Jianpin);
        assert!(g.segmentations(8).iter().all(|p| p.len() == 3));
        // 混着全拼：zh + chi
        let g = graph("zhchi", GraphMode::Mixed);
        assert!(g
            .segmentations(32)
            .iter()
            .any(|p| p.len() == 2 && p[0].query() == SyllableQuery::Jianpin { letter: b'Z' }));
    }

    #[test]
    fn jianpin_rejects_non_initial() {
        let g = graph("za", GraphMode::Jianpin);
        assert!(!g.has_complete_path(), "a 不能作简拼首字母");
    }

    #[test]
    fn trailing_r_marks_erhua() {
        let g = graph("huar", GraphMode::Full);
        let segs = g.segmentations(16);
        assert!(
            segs.iter()
                .any(|p| p.len() == 1 && texts(p) == vec!["huar"]),
            "huar 应产生 hua 的儿化边: {:?}",
            segs
        );
    }

    #[test]
    fn medial_r_alone_does_not_count_as_a_full_explanation() {
        // shurfa 只有 shur'fa 切得开：r 多半是声母，得接着试简拼（#330）
        let g = graph("shurfa", GraphMode::Full);
        assert!(g.has_exact_path());
        assert!(!g.has_path_without_medial_erhua(true));
        // 末尾的儿化、不靠儿化也切得开的照旧
        assert!(graph("huar", GraphMode::Full).has_path_without_medial_erhua(true));
        assert!(graph("shurufa", GraphMode::Full).has_path_without_medial_erhua(true));
        assert!(!graph("huarhao", GraphMode::Full).has_path_without_medial_erhua(true));
    }

    #[test]
    fn apostrophe_r_marks_erhua() {
        let g = graph("hua'r", GraphMode::Full);
        let segs = g.segmentations(16);
        assert!(
            segs.iter()
                .any(|p| p.len() == 1 && texts(p) == vec!["huar"]),
            "hua'r 应产生 hua 的儿化边: {:?}",
            segs
        );
    }

    fn typo_graph(text: &str) -> SyllableGraph {
        SyllableGraph::build(
            &parse(text).unwrap(),
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: true,
                completion: false,
            },
        )
    }

    fn has_typo_path(text: &str, want: &[&str]) -> bool {
        let g = typo_graph(text);
        g.segmentations(4096).iter().any(|p| {
            let mut q = Vec::new();
            for e in p {
                e.push_queries(&mut q);
            }
            q.iter().map(|x| x.display()).collect::<Vec<_>>() == want
        })
    }

    #[test]
    fn typo_edges_cover_common_mistakes() {
        assert!(has_typo_path("nihso", &["ni", "hao"]), "相邻键替换");
        assert!(has_typo_path("zhnog", &["zhong"]), "音节内对调");
        assert!(has_typo_path("nhiao", &["ni", "hao"]), "跨音节对调");
        assert!(has_typo_path("haoo", &["hao"]), "多按");
        assert!(has_typo_path("zhng", &["zhong"]), "漏按");
    }

    #[test]
    fn typo_edges_are_off_by_default_and_marked() {
        assert!(!graph("nihso", GraphMode::Full).has_complete_path());
        let g = typo_graph("nihso");
        assert!(g.has_complete_path());
        assert!(!g.has_exact_path());
        assert!(typo_graph("nihao").has_exact_path());
    }
}
