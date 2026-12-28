//! 候选特征、基础线性打分，以及 LTR 钩子。
//!
//! 特征名严格采用 WeType 排序链路中已确认的 23 个名字。默认权重只是让
//! 骨架能跑通的占位值，并非从 WeType 超参数文件还原的数值；接入
//! hpmac_base.bin / LightGBM 模型后再标定。

use std::sync::Arc;

/// 特征名列表，顺序必须与 Feature 字段一致（也用于 LTR 的向量化）。
pub const FEATURE_NAMES: [&str; 23] = [
    "kind",
    "typo_count",
    "history_count",
    "complete_count",
    "history_time_diff",
    "context_bigram_score",
    "user_word_rollback_score",
    "lm_score_with_previous_txt",
    "head_word_nnlm",
    "hot_val_conf",
    "with_context",
    "user_tail_conf",
    "coverage_score",
    "ltr_valid",
    "history_use_count",
    "history_hot_val",
    "prob",
    "context_flag",
    "full_jianpin",
    "prefix_completion",
    "other_completion",
    "typo",
    "force_emit",
];

pub const FEATURE_COUNT: usize = FEATURE_NAMES.len();

/// 候选特征。除 kind 外都按浮点数处理，方便直接喂给线性/LTR 模型。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Feature {
    /// 候选类型：0=词，1=整句；分类特征。
    pub kind: f32,
    pub typo_count: f32,
    pub history_count: f32,
    pub complete_count: f32,
    pub history_time_diff: f32,
    pub context_bigram_score: f32,
    pub user_word_rollback_score: f32,
    pub lm_score_with_previous_txt: f32,
    pub head_word_nnlm: f32,
    pub hot_val_conf: f32,
    pub with_context: f32,
    pub user_tail_conf: f32,
    pub coverage_score: f32,
    pub ltr_valid: f32,
    pub history_use_count: f32,
    pub history_hot_val: f32,
    pub prob: f32,
    pub context_flag: f32,
    pub full_jianpin: f32,
    pub prefix_completion: f32,
    pub other_completion: f32,
    pub typo: f32,
    pub force_emit: f32,
    /// 不是排序特征（不进 [`Feature::to_vector`]，权重里没有它）：这个候选是模糊音关着时
    /// 模糊音兜底加进来的（`penyou` -> 朋友），不是照着打的读音。排序规则用它区分「照着打的整词」。
    pub fuzzy: bool,
    /// 不是排序特征：整条路径上的纠错全部是「两键按反 / 中文习惯序反」（如 `rugou -> 如果`），
    /// 用于在原读音仅拼出散字时放行高置信单整词纠错升首位。
    pub swap_only: bool,
}

impl Feature {
    pub fn to_vector(self) -> [f32; FEATURE_COUNT] {
        [
            self.kind,
            self.typo_count,
            self.history_count,
            self.complete_count,
            self.history_time_diff,
            self.context_bigram_score,
            self.user_word_rollback_score,
            self.lm_score_with_previous_txt,
            self.head_word_nnlm,
            self.hot_val_conf,
            self.with_context,
            self.user_tail_conf,
            self.coverage_score,
            self.ltr_valid,
            self.history_use_count,
            self.history_hot_val,
            self.prob,
            self.context_flag,
            self.full_jianpin,
            self.prefix_completion,
            self.other_completion,
            self.typo,
            self.force_emit,
        ]
    }
}

/// 线性权重。字段与 Feature 一一对应。
#[derive(Clone, Copy, Debug)]
pub struct FeatureWeights {
    pub kind: f32,
    pub typo_count: f32,
    pub history_count: f32,
    pub complete_count: f32,
    pub history_time_diff: f32,
    pub context_bigram_score: f32,
    pub user_word_rollback_score: f32,
    pub lm_score_with_previous_txt: f32,
    pub head_word_nnlm: f32,
    pub hot_val_conf: f32,
    pub with_context: f32,
    pub user_tail_conf: f32,
    pub coverage_score: f32,
    pub ltr_valid: f32,
    pub history_use_count: f32,
    pub history_hot_val: f32,
    pub prob: f32,
    pub context_flag: f32,
    pub full_jianpin: f32,
    pub prefix_completion: f32,
    pub other_completion: f32,
    pub typo: f32,
    pub force_emit: f32,
}

impl Default for FeatureWeights {
    fn default() -> Self {
        // 占位权重：只保证“更可能、覆盖率更高、纠错更少”的词排前面。
        Self {
            kind: 0.0,
            typo_count: -1.5,
            // 历史只看热度（history_hot_val）：次数线性加分会无限涨，
            // 时间差的 ln(1+秒) 会让「一小时前选过」比「从没选过」还靠后
            history_count: 0.0,
            complete_count: 0.0,
            history_time_diff: 0.0,
            // 上下文二元分是 path.score 之外的新信息。以前给 2.0，是因为「我要」「不知道」这类
            // 语料里被并成一个词的搭配分数偏低，得靠放大才压得过偶然见过的「我腰」；现在这些搭配
            // 有保底分（MERGED_PAIR_SCORE），放大反而让低频偶然搭配（不 + 咬）压过字频。
            // 实测逐词带上文 top1：2.0 → 86.1%，1.0 → 88.6%，0.5 → 88.4%
            // （tools/tune_weights.py 在评测集上自动调的，2026-11-17，见 docs/ENGINE.md「排序参数」）：原来是 1.0
            context_bigram_score: 1.5,
            // 回滚分 >= 0，表示用户词被连续跳过或退格拒绝的惩罚强度
            user_word_rollback_score: -1.5,
            // 这一项已经计入 path.score，再叠加就是重复计权
            lm_score_with_previous_txt: 0.0,
            // （tools/tune_weights.py 在评测集上自动调的，2026-11-17，见 docs/ENGINE.md「排序参数」）。单独调它时（别的参数是原来的值）0.5 最好；
            // 和上面几个一起调以后 1.5 最好（语言模型权重降到 0.85，字级模型要补上这部分）
            head_word_nnlm: 1.5,
            hot_val_conf: 0.3,
            with_context: 0.1,
            user_tail_conf: 0.3,
            coverage_score: 2.0,
            ltr_valid: 0.0,
            history_use_count: 0.0,
            // ln(1+热度)：选过一次约 +2.1，两次 +3.3，五次 +5.4
            history_hot_val: 3.0,
            // prob 是 path.score 的单调变换，再乘权重只会放大基础分
            prob: 0.0,
            context_flag: 0.0,
            full_jianpin: -0.3,
            prefix_completion: -0.2,
            other_completion: -0.2,
            typo: -1.0,
            force_emit: 0.0,
        }
    }
}

impl FeatureWeights {
    pub fn dot(&self, f: &Feature) -> f32 {
        self.kind * f.kind
            + self.typo_count * f.typo_count
            + self.history_count * f.history_count
            + self.complete_count * f.complete_count
            + self.history_time_diff * f.history_time_diff
            + self.context_bigram_score * f.context_bigram_score
            + self.user_word_rollback_score * f.user_word_rollback_score
            + self.lm_score_with_previous_txt * f.lm_score_with_previous_txt
            + self.head_word_nnlm * f.head_word_nnlm
            + self.hot_val_conf * f.hot_val_conf
            + self.with_context * f.with_context
            + self.user_tail_conf * f.user_tail_conf
            + self.coverage_score * f.coverage_score
            + self.ltr_valid * f.ltr_valid
            + self.history_use_count * f.history_use_count
            + self.history_hot_val * f.history_hot_val
            + self.prob * f.prob
            + self.context_flag * f.context_flag
            + self.full_jianpin * f.full_jianpin
            + self.prefix_completion * f.prefix_completion
            + self.other_completion * f.other_completion
            + self.typo * f.typo
            + self.force_emit * f.force_emit
    }
}

/// LTR 模型钩子（LightGBM / 神经重排都可以实现它）。
pub trait LtrModel: Send + Sync {
    fn score(&self, feature: &Feature) -> f32;
}

/// 轻量纯 Rust GBDT（梯度提升决策树）排序模型，零外部运行时依赖、单次打分无堆分配。
/// 节点数组采用紧凑扁平结构：`left == 0 && right == 0` 表示叶子节点，返回 `leaf_value`。
#[derive(Clone, Debug)]
struct GbdtNode {
    feature_idx: u8,
    threshold: f32,
    left: u16,
    right: u16,
    leaf_value: f32,
}

#[derive(Clone, Debug)]
pub struct GbdtModel {
    base_score: f32,
    scale: f32,
    trees: Vec<Vec<GbdtNode>>,
}

const BUILTIN_GBDT_JSON: &str = include_str!("../data/ltr_gbdt.json");

impl GbdtModel {
    /// 加载内嵌的开源语料训练轻量 GBDT 模型；若尚未训练（空树集合）返回 `None`。
    pub fn builtin() -> Option<Self> {
        Self::from_json_str(BUILTIN_GBDT_JSON)
            .ok()
            .filter(|m| !m.trees.is_empty())
    }

    pub fn load<P: AsRef<std::path::Path>>(path: P) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path.as_ref())?;
        Self::from_json_str(&text)
    }

    /// 从紧凑 JSON 解析 GBDT 模型（严格校验字段类型、有限性、无半零节点及 DAG 拓扑序防环路）：
    /// `{"version":1,"base_score":0.0,"scale":1.0,"trees":[[[feat,thresh,left,right,leaf], ...]]}`
    pub fn from_json_str(json: &str) -> anyhow::Result<Self> {
        let v: serde_json::Value = serde_json::from_str(json)?;
        let base_score = v
            .get("base_score")
            .and_then(|x| x.as_f64())
            .ok_or_else(|| anyhow::anyhow!("缺少合法 base_score"))? as f32;
        let scale = v
            .get("scale")
            .and_then(|x| x.as_f64())
            .ok_or_else(|| anyhow::anyhow!("缺少合法 scale"))? as f32;
        if !base_score.is_finite() || !scale.is_finite() {
            anyhow::bail!("base_score 或 scale 非有限实数");
        }
        let mut trees = Vec::new();
        if let Some(arr) = v.get("trees").and_then(|x| x.as_array()) {
            for tree_val in arr {
                let Some(node_arr) = tree_val.as_array() else {
                    continue;
                };
                if node_arr.is_empty() || node_arr.len() > u16::MAX as usize {
                    continue;
                }
                let node_len_u64 = node_arr.len() as u64;
                let mut nodes = Vec::with_capacity(node_arr.len());
                let mut valid = true;
                for (cur_idx, n) in node_arr.iter().enumerate() {
                    let Some(tuple) = n.as_array() else {
                        valid = false;
                        break;
                    };
                    if tuple.len() != 5 {
                        valid = false;
                        break;
                    }
                    let (Some(fidx), Some(thresh_f64), Some(left_u64), Some(right_u64), Some(leaf_f64)) = (
                        tuple[0].as_u64(),
                        tuple[1].as_f64(),
                        tuple[2].as_u64(),
                        tuple[3].as_u64(),
                        tuple[4].as_f64(),
                    ) else {
                        valid = false;
                        break;
                    };
                    let thresh = thresh_f64 as f32;
                    let leaf = leaf_f64 as f32;
                    let is_leaf = left_u64 == 0 && right_u64 == 0;
                    // 内部节点必须两子节点均非 0 且严格大于当前节点下标（保证严格有向无环拓扑）
                    let valid_children = is_leaf
                        || (left_u64 > cur_idx as u64
                            && right_u64 > cur_idx as u64
                            && left_u64 < node_len_u64
                            && right_u64 < node_len_u64);
                    if fidx >= FEATURE_COUNT as u64
                        || !valid_children
                        || !thresh.is_finite()
                        || !leaf.is_finite()
                    {
                        valid = false;
                        break;
                    }
                    let (Ok(fidx_u8), Ok(left_u16), Ok(right_u16)) = (
                        u8::try_from(fidx),
                        u16::try_from(left_u64),
                        u16::try_from(right_u64),
                    ) else {
                        valid = false;
                        break;
                    };
                    nodes.push(GbdtNode {
                        feature_idx: fidx_u8,
                        threshold: thresh,
                        left: left_u16,
                        right: right_u16,
                        leaf_value: leaf,
                    });
                }
                if valid && !nodes.is_empty() {
                    trees.push(nodes);
                }
            }
        }
        Ok(Self {
            base_score,
            scale,
            trees,
        })
    }

    pub fn tree_count(&self) -> usize {
        self.trees.len()
    }

    #[inline]
    fn eval_tree(nodes: &[GbdtNode], vec: &[f32; FEATURE_COUNT]) -> f32 {
        let mut idx = 0usize;
        for _ in 0..32 {
            let Some(node) = nodes.get(idx) else {
                return 0.0;
            };
            if node.left == 0 && node.right == 0 {
                return node.leaf_value;
            }
            let raw_val = vec.get(node.feature_idx as usize).copied().unwrap_or(0.0);
            let val = if raw_val.is_finite() { raw_val } else { 0.0 };
            idx = if val <= node.threshold {
                node.left as usize
            } else {
                node.right as usize
            };
        }
        0.0
    }
}

impl LtrModel for GbdtModel {
    fn score(&self, feature: &Feature) -> f32 {
        if self.trees.is_empty() {
            return 0.0;
        }
        let vec = feature.to_vector();
        let mut sum = self.base_score;
        for tree in &self.trees {
            sum += Self::eval_tree(tree, &vec);
        }
        let out = sum * self.scale;
        if out.is_finite() {
            out
        } else {
            0.0
        }
    }
}

/// 排序器接口。
pub trait Ranker: Send + Sync {
    fn base_score(&self, feature: &Feature) -> f32;

    /// 返回 None 表示没有 LTR 模型。
    fn ltr(&self, _feature: &Feature) -> Option<f32> {
        None
    }

    fn has_ltr(&self) -> bool {
        false
    }

    fn score(&self, feature: &Feature) -> f32 {
        self.base_score(feature) + self.ltr(feature).unwrap_or(0.0)
    }
}

/// 线性打分器，预留 LTR 钩子。
pub struct LinearRanker {
    pub weights: FeatureWeights,
    ltr_model: Option<Arc<dyn LtrModel>>,
    ltr_weight: f32,
}

impl Default for LinearRanker {
    fn default() -> Self {
        Self {
            weights: FeatureWeights::default(),
            ltr_model: None,
            ltr_weight: 1.0,
        }
    }
}

impl LinearRanker {
    pub fn new(weights: FeatureWeights) -> Self {
        Self {
            weights,
            ltr_model: None,
            ltr_weight: 1.0,
        }
    }

    /// 接入 LTR 模型；分数按 ltr_weight 叠加到线性分上。
    pub fn with_ltr(mut self, model: Arc<dyn LtrModel>, ltr_weight: f32) -> Self {
        self.ltr_model = Some(model);
        self.ltr_weight = ltr_weight;
        self
    }
}

impl Ranker for LinearRanker {
    fn base_score(&self, feature: &Feature) -> f32 {
        self.weights.dot(feature)
    }

    fn ltr(&self, feature: &Feature) -> Option<f32> {
        self.ltr_model
            .as_ref()
            .map(|model| self.ltr_weight * model.score(feature))
    }

    fn has_ltr(&self) -> bool {
        self.ltr_model.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ConstantLtr(f32);

    impl LtrModel for ConstantLtr {
        fn score(&self, _feature: &Feature) -> f32 {
            self.0
        }
    }

    #[test]
    fn feature_names_match_count() {
        assert_eq!(FEATURE_NAMES.len(), FEATURE_COUNT);
    }

    #[test]
    fn linear_dot_product() {
        let f = Feature {
            prob: 0.5,
            coverage_score: 1.0,
            ..Feature::default()
        };
        let weights = FeatureWeights::default();
        let ranker = LinearRanker::new(weights);
        let expected = 0.5 * weights.prob + weights.coverage_score;
        assert!((ranker.base_score(&f) - expected).abs() < 1e-6);
    }

    #[test]
    fn ltr_hook_adds_score() {
        let ranker = LinearRanker::default().with_ltr(Arc::new(ConstantLtr(2.5)), 1.0);
        let f = Feature::default();
        assert_eq!(ranker.ltr(&f), Some(2.5));
        assert!(ranker.has_ltr());
        assert!((ranker.score(&f) - 2.5).abs() < 1e-6);
    }

    #[test]
    fn vector_order() {
        let f = Feature {
            kind: 1.0,
            force_emit: 2.0,
            ..Default::default()
        };
        let v = f.to_vector();
        assert_eq!(v[0], 1.0);
        assert_eq!(v[FEATURE_COUNT - 1], 2.0);
    }

    #[test]
    fn gbdt_builtin_loads_and_scores_finitely() {
        let model = GbdtModel::builtin().expect("应成功加载内嵌轻量 GBDT 模型");
        assert!(model.tree_count() >= 1);
        let f = Feature {
            coverage_score: 1.0,
            prob: 0.9,
            head_word_nnlm: -0.2,
            ..Feature::default()
        };
        let s = model.score(&f);
        assert!(s.is_finite(), "GBDT 打分应为有限实数: {s}");
        // 非法特征索引、字符串节点、半零节点、环路、非有限 base_score 均应安全拒绝
        let bad = GbdtModel::from_json_str(
            r#"{"version":1,"base_score":0.0,"scale":1.0,"trees":[[[99,0.5,1,2,0.0],[0,0,0,0,1.0],[0,0,0,0,2.0]],[["bad","x",-1,-2,9.0]],[[0,0.5,0,1,0.0],[0,0,0,0,1.0]],[[0,0.5,0,0,1.0]]]}"#,
        )
        .unwrap();
        assert_eq!(bad.tree_count(), 1);
        assert!(GbdtModel::from_json_str(r#"{"base_score":1e40,"scale":1.0,"trees":[]}"#).is_err());
        // NaN 特征值不得传播 NaN
        let nan_f = Feature {
            prob: f32::NAN,
            coverage_score: f32::INFINITY,
            ..Feature::default()
        };
        assert!(model.score(&nan_f).is_finite());
    }
}

impl FeatureWeights {
    /// 按特征名改权重，返回是否命中。用于命令行调参。
    pub fn set_by_name(&mut self, name: &str, value: f32) -> bool {
        match name {
            "kind" => self.kind = value,
            "typo_count" => self.typo_count = value,
            "history_count" => self.history_count = value,
            "complete_count" => self.complete_count = value,
            "history_time_diff" => self.history_time_diff = value,
            "context_bigram_score" => self.context_bigram_score = value,
            "user_word_rollback_score" => self.user_word_rollback_score = value,
            "lm_score_with_previous_txt" => self.lm_score_with_previous_txt = value,
            "head_word_nnlm" => self.head_word_nnlm = value,
            "hot_val_conf" => self.hot_val_conf = value,
            "with_context" => self.with_context = value,
            "user_tail_conf" => self.user_tail_conf = value,
            "coverage_score" => self.coverage_score = value,
            "ltr_valid" => self.ltr_valid = value,
            "history_use_count" => self.history_use_count = value,
            "history_hot_val" => self.history_hot_val = value,
            "prob" => self.prob = value,
            "context_flag" => self.context_flag = value,
            "full_jianpin" => self.full_jianpin = value,
            "prefix_completion" => self.prefix_completion = value,
            "other_completion" => self.other_completion = value,
            "typo" => self.typo = value,
            "force_emit" => self.force_emit = value,
            _ => return false,
        }
        true
    }

    /// 解析 `a=1,b=-0.5` 形式的覆盖串。
    pub fn apply_pairs(&mut self, spec: &str) -> Result<(), String> {
        for pair in spec.split(',').filter(|p| !p.trim().is_empty()) {
            let (name, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("权重项应为 名称=数值: {pair}"))?;
            let value: f32 = value
                .trim()
                .parse()
                .map_err(|_| format!("权重不是数字: {pair}"))?;
            if !self.set_by_name(name.trim(), value) {
                return Err(format!("未知特征名: {name}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod weight_tests {
    use super::*;

    #[test]
    fn applies_pairs_by_name() {
        let mut w = FeatureWeights::default();
        w.apply_pairs("prob=1.5, coverage_score=-0.5").unwrap();
        assert_eq!(w.prob, 1.5);
        assert_eq!(w.coverage_score, -0.5);
    }

    #[test]
    fn rejects_unknown_names() {
        let mut w = FeatureWeights::default();
        assert!(w.apply_pairs("nope=1").is_err());
        assert!(w.apply_pairs("prob=abc").is_err());
        assert!(w.apply_pairs("prob").is_err());
    }
}

impl FeatureWeights {
    /// 按 FEATURE_NAMES 顺序导出成数组，便于做数值优化。
    pub fn to_array(&self) -> [f32; FEATURE_COUNT] {
        [
            self.kind,
            self.typo_count,
            self.history_count,
            self.complete_count,
            self.history_time_diff,
            self.context_bigram_score,
            self.user_word_rollback_score,
            self.lm_score_with_previous_txt,
            self.head_word_nnlm,
            self.hot_val_conf,
            self.with_context,
            self.user_tail_conf,
            self.coverage_score,
            self.ltr_valid,
            self.history_use_count,
            self.history_hot_val,
            self.prob,
            self.context_flag,
            self.full_jianpin,
            self.prefix_completion,
            self.other_completion,
            self.typo,
            self.force_emit,
        ]
    }

    pub fn from_array(w: [f32; FEATURE_COUNT]) -> Self {
        Self {
            kind: w[0],
            typo_count: w[1],
            history_count: w[2],
            complete_count: w[3],
            history_time_diff: w[4],
            context_bigram_score: w[5],
            user_word_rollback_score: w[6],
            lm_score_with_previous_txt: w[7],
            head_word_nnlm: w[8],
            hot_val_conf: w[9],
            with_context: w[10],
            user_tail_conf: w[11],
            coverage_score: w[12],
            ltr_valid: w[13],
            history_use_count: w[14],
            history_hot_val: w[15],
            prob: w[16],
            context_flag: w[17],
            full_jianpin: w[18],
            prefix_completion: w[19],
            other_completion: w[20],
            typo: w[21],
            force_emit: w[22],
        }
    }
}
