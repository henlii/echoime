//! WowType 拼音引擎骨架。
//!
//! 流水线：
//! 输入预处理 -> 音节图 -> 束搜索（词典 + 二元 LM） -> 特征/线性打分 -> 候选。
//! LTR / 神经重排 / MixRank 只在接口上预留，尚未接入真实模型。

pub mod autospace;
pub mod beam;
pub mod calc;
pub mod clipboard;
pub mod cloud_rerank;
pub mod convert;
pub mod datamark;
pub mod datetime;
pub mod devlog;
pub mod devlog_ffi;
pub mod emoji;
pub mod ffi;
pub mod fsutil;
pub mod graph;
pub mod jianpin_dict;
pub mod learn;
pub mod lexicon;
mod lexstore;
pub mod llama;
pub mod lm;
pub mod nnlm;
pub mod platform;
pub mod preedit;
pub mod rank;
pub mod recent_emoji;
pub mod saver;
pub mod session;
pub mod session_ffi;
pub mod shuangpin;
pub mod stats;
pub mod stats_ffi;
pub mod syllable;
pub mod symbols;
pub mod t9;
#[cfg(feature = "sync")]
pub mod sync_ffi;
#[cfg(not(feature = "sync"))]
pub mod sync_stub;
pub mod train;
pub mod translate;
pub mod translate_ffi;
#[cfg(feature = "voice")]
pub mod voice_ffi;
#[cfg(not(feature = "voice"))]
pub mod voice_stub;
pub mod wordlm;
pub mod wubi;

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

pub use crate::beam::{beam_search, BeamConfig, BeamPath, BeamWord};
pub use crate::convert::Converter;
pub use crate::graph::{Edge, EdgeKind, GraphMode, GraphOptions, SyllableGraph};
pub use crate::learn::{LearnedLm, UserPairs};
pub use crate::lexicon::{
    FuzzyLexicon, LexEntry, Lexicon, MemoryLexicon, SyllableKey, UserLexicon,
};
pub use crate::lm::{ArpaLm, BigramLm, LanguageModel};
pub use crate::rank::{
    Feature, FeatureWeights, LinearRanker, LtrModel, Ranker, FEATURE_COUNT, FEATURE_NAMES,
};
pub use crate::syllable::{
    is_valid, parse, split, ParseError, ParsedInput, Syllable, SyllableId, SyllableQuery, SYLLABLES,
};

/// 最终候选。
#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    pub pinyin: String,
    pub score: f64,
    pub features: Feature,
    pub words: Vec<CandidateWord>,
    /// 这个候选用掉了原始输入的前多少字节。
    ///
    /// 整句候选等于输入长度；句首词候选（长句先选「你好」，剩下的接着打）更短，
    /// 前端上屏后应把剩余部分留在输入框里继续转换。
    pub consumed: usize,
}

/// 候选内的一个分词。
#[derive(Clone, Debug)]
pub struct CandidateWord {
    pub text: String,
    pub pinyin: String,
    pub freq: f64,
    pub known: bool,
}

/// 引擎配置。
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub beam: BeamConfig,
    pub max_candidates: usize,
    /// 全拼走不通时是否尝试简拼（zg -> 中国）。
    pub jianpin_fallback: bool,
    /// 是否启用模糊音（总开关）。
    pub fuzzy: bool,
    /// 打开的模糊音分组（`syllable::fuzzy::*` 位掩码），默认平翘舌 + 前后鼻音。
    pub fuzzy_groups: u32,
    /// 每用一处模糊音（一个声母或韵母）多出的代价（自然对数），越大越靠后。
    pub fuzzy_penalty: f64,
    /// 模糊音关着时的兜底：精确读音只能凑出硬拼的结果（yingai -> 因该），而按模糊音
    /// 是个常用词（应该）时，把这个词也给出来。见 [`Engine::fuzzy_fallback`]。
    pub fuzzy_fallback: bool,
    /// 是否使用双拼。
    pub shuangpin: bool,
    /// 双拼方案（自然码、小鹤……）。
    pub shuangpin_scheme: crate::shuangpin::Scheme,
    /// 双拼的简拼：每个键都是声母时（`sm` -> 什么）也当成只打了声母的全拼简拼。
    /// 同样的键按双拼读得通、有词时（小鹤的 `zg` 是 zeng），双拼读出来的排在前面，简拼的词只往后加，
    /// 见 [`Engine::shuangpin_candidates`]。还要 [`EngineConfig::jianpin_fallback`] 开着。
    pub shuangpin_abbrev: bool,
    /// 是否在候选末尾追加原始输入（英文/未登录串）。
    pub english_candidate: bool,
    /// 是否把候选转成繁体。
    pub traditional: bool,
    /// 选词达到阈值后自动加入用户词库。
    pub auto_learn: bool,
    /// 自动学习阈值（选多少次后进用户词库）。
    pub auto_learn_threshold: u32,
    /// 按错键纠错（相邻键、两键按反、多按/漏按）。双拼下不生效。
    pub typo_correction: bool,
    /// 句首词候选最多几个（0 表示不给）。长句打错时可以先选开头的词。
    pub prefix_candidates: usize,
    /// 前面几页之后把剩下的词全补上（整个输入的同音词、句首词、单字），直到
    /// `max_candidates`。关掉时只给最可能的那几页。
    pub more_candidates: bool,
    /// 有神经语言模型时，按束搜索分数取前几条整句用它重排（0 表示不用）。
    pub nnlm_rerank: usize,
    /// 联想预测的 NNLM 多字束搜索最大步数（1..=4，桌面端默认 4，移动端建议 2）。
    pub associate_beam_depth: usize,
}

/// 上文末尾和候选连起来本身是一个词（我 + 要 = 我要）时，上文排序特征至少给这么多
/// （自然对数，和语言模型的分数同一个尺度）。见 [`Engine::word_lm_context_score`]。
pub const MERGED_PAIR_SCORE: f64 = 1.5;

/// 分几次选出来的词，多长以内当成用户造的词（人名、术语、成语大多在四个字以内）。
pub const COMPOSED_WORD_MAX_CHARS: usize = 4;
/// 从候选框里主动选英文原串的自动学习门槛：
/// - 显式含大写或长度 >= 4 的非拼音词：显式点选 1 次即收下；
/// - 全小写合法拼音或长度 <= 3 的短串：需点选 2 次才收下；
/// 全部按 30 天半衰期衰减，长期未用自动退出已学态（回车上屏不走这里，避免记录密码）。
const ENGLISH_AUTO_LEARN_THRESHOLD: f64 = 1.0;
/// 短串或合法拼音词需近期点选 2 次收词：设为 1.5 使单次 1.0 不收，30 天半衰期内隔天第 2 次仍可收下。
const ENGLISH_SHORT_OR_PINYIN_LEARN_THRESHOLD: f64 = 1.5;
/// 退格即时负反馈的有效窗口（90 秒）：刚上屏即被退格删掉的候选在此窗口内重打同一编码时降权。
const BACKSPACE_DEMOTE_TTL_MS: u64 = 90_000;
/// 退格删词后关联后续改选为持久化纠偏对的时间窗口（30 秒）。
const CORRECTION_WINDOW_MS: u64 = 30_000;
/// 最近一次查询快照有效期（60 秒），用于自动绑定简拼选词键和检测跳过首候选。
const SNAPSHOT_TTL_MS: u64 = 60_000;
/// 会话级短期话题词缓存上限（仅内存，不落盘）。
const SESSION_TOPIC_CAP: usize = 28;

/// 高频科技与日常英文缩写标准写法（兼作中英混排锚点、语音热词与大小写还原）。
const TECH_ENGLISH_WORDS: &[(&str, &str)] = &[
    ("ai", "AI"), ("ios", "iOS"), ("api", "API"), ("app", "App"), ("wifi", "WiFi"),
    ("pdf", "PDF"), ("ppt", "PPT"), ("doc", "Doc"), ("xls", "XLS"), ("zip", "ZIP"),
    ("github", "GitHub"), ("gitlab", "GitLab"), ("gitee", "Gitee"),
    ("iphone", "iPhone"), ("ipad", "iPad"), ("macos", "macOS"), ("macbook", "MacBook"), ("airpods", "AirPods"),
    ("vscode", "VSCode"), ("wechat", "WeChat"), ("docker", "Docker"), ("python", "Python"),
    ("linux", "Linux"), ("android", "Android"), ("windows", "Windows"), ("rust", "Rust"),
    ("swift", "Swift"), ("kotlin", "Kotlin"), ("java", "Java"), ("golang", "Golang"), ("go", "Go"),
    ("llm", "LLM"), ("gpt", "GPT"), ("chatgpt", "ChatGPT"), ("claude", "Claude"), ("gemini", "Gemini"),
    ("openai", "OpenAI"), ("deepseek", "DeepSeek"), ("cursor", "Cursor"), ("copilot", "Copilot"), ("codex", "Codex"),
    ("ollama", "Ollama"), ("vllm", "vLLM"), ("comfyui", "ComfyUI"), ("lora", "LoRA"), ("cuda", "CUDA"), ("onnx", "ONNX"),
    ("echoime", "EchoIME"), ("rime", "Rime"), ("webdav", "WebDAV"), ("huggingface", "HuggingFace"),
    ("nginx", "Nginx"), ("redis", "Redis"), ("mysql", "MySQL"), ("postgres", "Postgres"), ("sqlite", "SQLite"),
    ("nodejs", "NodeJS"), ("react", "React"), ("nextjs", "NextJS"), ("typescript", "TypeScript"), ("javascript", "JavaScript"),
    ("markdown", "Markdown"), ("oauth", "OAuth"), ("jwt", "JWT"), ("grpc", "gRPC"), ("graphql", "GraphQL"),
    ("prometheus", "Prometheus"), ("grafana", "Grafana"), ("tailscale", "Tailscale"), ("cloudflare", "Cloudflare"),
    ("vercel", "Vercel"), ("supabase", "Supabase"), ("notion", "Notion"), ("figma", "Figma"),
    ("slack", "Slack"), ("discord", "Discord"), ("telegram", "Telegram"), ("youtube", "YouTube"),
    ("twitter", "Twitter"), ("tiktok", "TikTok"), ("bilibili", "Bilibili"), ("steam", "Steam"), ("xbox", "Xbox"),
    ("sdk", "SDK"), ("cli", "CLI"), ("gui", "GUI"),
    ("ui", "UI"), ("ux", "UX"), ("ip", "IP"), ("id", "ID"), ("os", "OS"), ("io", "IO"),
    ("url", "URL"), ("ssh", "SSH"), ("tcp", "TCP"), ("udp", "UDP"), ("dns", "DNS"),
    ("vpn", "VPN"), ("tls", "TLS"), ("ssl", "SSL"), ("http", "HTTP"), ("https", "HTTPS"),
    ("html", "HTML"), ("css", "CSS"), ("json", "JSON"), ("yaml", "YAML"), ("xml", "XML"),
    ("sql", "SQL"), ("cpu", "CPU"), ("gpu", "GPU"), ("ram", "RAM"), ("ssd", "SSD"),
    ("usb", "USB"), ("apk", "APK"), ("ipa", "IPA"), ("exe", "EXE"), ("dll", "DLL"),
    ("asr", "ASR"), ("tts", "TTS"), ("ocr", "OCR"), ("rag", "RAG"), ("mcp", "MCP"),
    ("ime", "IME"), ("tsf", "TSF"), ("git", "Git"), ("vim", "Vim"), ("npm", "npm"),
    ("pip", "pip"), ("vip", "VIP"), ("bug", "bug"), ("diy", "DIY"),
    ("pr", "PR"), ("mr", "MR"), ("ci", "CI"), ("cd", "CD"), ("db", "DB"),
    ("js", "JS"), ("ts", "TS"), ("py", "py"), ("rs", "rs"), ("vr", "VR"), ("ar", "AR"),
    ("k8s", "K8s"), ("gpt4", "GPT4"), ("gpt4o", "GPT4o"), ("mp4", "MP4"), ("mp3", "MP3"),
    ("h264", "H264"), ("h265", "H265"), ("ipv4", "IPv4"), ("ipv6", "IPv6"),
    ("http2", "HTTP2"), ("http3", "HTTP3"), ("vue3", "Vue3"), ("es6", "ES6"),
    ("5g", "5G"), ("4g", "4G"), ("3d", "3D"), ("2d", "2D"), ("win11", "Win11"), ("win10", "Win10"), ("ps5", "PS5"),
];

fn lookup_tech_english(lower: &str) -> Option<&'static str> {
    TECH_ENGLISH_WORDS
        .iter()
        .find(|&&(k, _)| k == lower)
        .map(|&(_, v)| v)
}

/// 供上层语音后处理与热词模块复用的科技英文标准写法查询。
pub fn lookup_tech_english_word(lower: &str) -> Option<&'static str> {
    lookup_tech_english(lower)
}

/// 返回内置科技英文词表 `(小写键, 标准写法)`。
pub fn tech_english_words() -> &'static [(&'static str, &'static str)] {
    TECH_ENGLISH_WORDS
}

/// 能拿来联想的词：都是字母、数字、汉字（没有标点、符号、`</s>` 这类记号），不是单个英文字母。
const ASSOCIATE_LM_PER_KEY: usize = 400;
const ASSOCIATE_LM_MIN_RAW: usize = 120;
const ASSOCIATE_LM_PER_CHAR: usize = 3;
const ASSOCIATE_LM_CAP: usize = 32;
/// 字级模型认为「下一个字是这个词的第一个字」的 log 概率低于这个就不拿来联想（学到的搭配不受限）。
const ASSOCIATE_MIN_LOGPROB: f64 = -5.2;
/// 候选重排时纳入联合打分的右文（光标后文本）最大字数与权重。
const MAX_RIGHT_SCORE_CHARS: usize = 3;
const RIGHT_CONTEXT_WEIGHT: f64 = 0.9;
const RIGHT_RERANK_TOP: usize = 4;
const ASSOCIATE_RIGHT_WEIGHT: f64 = 0.95;
/// 标点后的高频自然衔接候选种子（20 个核心词，与 NNLM 束搜索共同参与联合打分）。
const POST_PUNCT_SEEDS: &[&str] = &[
    "但是", "所以", "不过", "而且", "因为", "然后", "还有", "如果", "其实", "我觉得",
    "我们", "现在", "今天", "明天", "可以", "应该", "还是", "没关系", "好的", "谢谢",
];

fn associable(word: &str) -> bool {
    let n = word.chars().count();
    n > 0 && word.chars().all(char::is_alphanumeric) && !(n == 1 && word.is_ascii())
}

fn is_assoc_punct(c: char) -> bool {
    matches!(
        c,
        '，' | '、' | '；' | '：' | '。' | '！' | '？' | ',' | ';' | ':' | '.' | '!' | '?' | '…' | '—'
    )
}

fn is_assoc_beam_char(c: char) -> bool {
    c.is_alphanumeric() && !c.is_ascii()
}

fn is_dangling_phrase_tail(c: char, char_len: usize) -> bool {
    if char_len >= 3 {
        matches!(
            c,
            '的' | '地' | '得' | '很' | '太' | '最' | '更' | '挺' | '蛮' | '超'
                | '不' | '没' | '把' | '被' | '让' | '跟' | '和' | '与' | '或' | '但' | '而' | '且'
                | '就' | '才' | '都' | '也' | '还' | '再' | '又' | '已' | '正' | '在' | '将' | '要'
                | '个' | '这' | '那' | '哪' | '每' | '某' | '各' | '之' | '其' | '所' | '第' | '么'
        )
    } else if char_len == 2 {
        matches!(
            c,
            '的' | '地' | '得' | '不' | '没' | '很' | '太' | '最' | '更'
                | '把' | '被' | '让' | '给' | '跟' | '和' | '就' | '才' | '都' | '也' | '还' | '再' | '又'
                | '个' | '这' | '那' | '哪' | '之' | '其' | '所' | '第' | '一'
        )
    } else {
        false
    }
}

/// 热度够不够收词：一会儿工夫连着选三次，热度会因为这几毫秒的衰减差一点点到 3，不能因此不收。
fn reached(heat: f64, threshold: f64) -> bool {
    heat + 0.01 >= threshold
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            beam: BeamConfig::default(),
            max_candidates: 10,
            jianpin_fallback: true,
            fuzzy: false,
            fuzzy_groups: crate::syllable::fuzzy::DEFAULT,
            fuzzy_penalty: 2.5,
            fuzzy_fallback: true,
            shuangpin: false,
            shuangpin_scheme: crate::shuangpin::Scheme::Ziranma,
            shuangpin_abbrev: true,
            english_candidate: true,
            traditional: false,
            auto_learn: true,
            auto_learn_threshold: 2,
            typo_correction: true,
            prefix_candidates: 16,
            more_candidates: true,
            nnlm_rerank: 10,
            associate_beam_depth: 4,
        }
    }
}

/// 用户历史里的一条记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryEntry {
    /// 热度：上次使用时的次数，已经按半衰期衰减过，可以带小数。到某个时刻的热度用 [`learn::decayed`] 算。
    pub count: f64,
    /// 上次使用时间（epoch 毫秒）。
    pub last_used_ms: u64,
}

/// 当前时间（epoch 毫秒）。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 拼音引擎。
pub struct Engine {
    /// 原始词库（只读）。
    base_lexicon: Arc<dyn Lexicon>,
    /// 基础词库 + 用户词的合并视图，束搜索实际用它。
    lexicon: Arc<UserLexicon>,
    /// 实际用的词级语言模型：通用模型，或者混上了领域模型（[`Engine::set_domain_lm`]）。
    lm: RwLock<Arc<dyn LanguageModel>>,
    /// 通用模型本身：换掉、去掉领域模型时从它重新混。
    general_lm: Arc<dyn LanguageModel>,
    ranker: Arc<dyn Ranker>,
    config: RwLock<EngineConfig>,
    /// 用户选词历史：候选文本 -> (次数, 上次时间)。
    history: RwLock<HashMap<String, HistoryEntry>>,
    /// 光标前已上屏的文本，用于上下文 bigram 与神经语言模型特征。
    context: RwLock<String>,
    /// 光标后文本（右文），用于句子中间插字/改词时的双向上下文重排与联想去重。
    right_context: RwLock<String>,
    /// 用户学到的词搭配（上一个词 -> 这个词）。
    pairs: RwLock<UserPairs>,
    /// 最近一次选的词的最后一个词；光标前的文本以它结尾时，下一个词和它组成搭配。
    last_word: RwLock<String>,
    /// 上一次 input() 给出的候选：文本 -> 分词，选词时用它知道整句是哪几个词。
    /// 分词是词库里的写法；开着繁体时显示的文本和转换前的文本都能查到。
    last_words: RwLock<HashMap<String, Vec<String>>>,
    /// 简繁字符映射表。
    converter: RwLock<Arc<Converter>>,
    /// 英文词表：小写编码 -> 上屏形式（github -> GitHub）。
    english: RwLock<Arc<HashMap<String, String>>>,
    /// 按小写编码排序的英文前缀表（用于 O(log N) 英文前缀补全）。
    english_sorted: RwLock<Arc<Vec<(String, String)>>>,
    /// 字级神经语言模型（微信输入法的 nlrgpt2，本机有才加载），给整句候选重排。
    nnlm: RwLock<Option<Arc<nnlm::Nnlm>>>,
    /// 五笔码表（选了五笔才载入，见 [`Engine::load_wubi`]）。
    wubi: RwLock<Option<Arc<wubi::WubiTable>>>,
    /// 候选新词：分几次选出来拼成、第一次出现的词，第二次再拼出来才收进用户词库。
    new_words: RwLock<HashMap<String, learn::NewWord>>,
    /// 忘掉的词和忘掉的时间（[`Engine::forget_word`]），跟输入习惯一起存，几个进程合并时用，见 [`learn::FORGOTTEN_TTL_MS`]。
    forgotten: RwLock<learn::Forgotten>,
    /// 用户从候选框里选过、收下的英文原串（`Verah`）：小写键 -> 写法与热度。
    user_english: RwLock<HashMap<String, learn::EnglishWord>>,
    /// 最近的学习改动（[`Engine::undo_learning`] 用）。
    journal: Mutex<learn::Journal>,
    /// 后台存盘（[`Engine::save_user_dict_async`]）。引擎释放时先写完。
    saver: saver::Saver,
    /// 手机端触屏按键空间备选表（与当前输入字母一一对应，桌面端保持空）。
    spatial_keys: RwLock<Vec<Vec<(u8, u16)>>>,
    /// 退格即时负反馈：刚上屏即被退格撤销的候选，在短期内重打同一编码时自动降权。
    recent_demoted: RwLock<HashMap<String, (String, u64)>>,
    /// 输入键选词映射（`k` 行）：简拼/前缀补全/T9 明确点选过的词下次优先置顶。
    key_picks: RwLock<learn::KeyPicks>,
    /// 用户词忽略/退格回滚惩罚（`r` 行），驱动 `user_word_rollback_score` 特征。
    rollbacks: RwLock<HashMap<String, HistoryEntry>>,
    /// 持久化退格改选纠偏对（`c` 行，`错词 -> 对词`）。
    corrections: RwLock<learn::Corrections>,
    /// 最近一次查询的 `(标准化输入键, 前若干中文候选词库形态, 时间戳)`，用于自动绑定键与跳过检测。
    last_query_snapshot: RwLock<Option<(String, Vec<String>, u64)>>,
    /// 刚发生退格拒绝的 `(输入键, 被拒词, 时间戳)`，30 秒内改选其他词即持久化为纠偏对。
    pending_correction: RwLock<Option<(String, String, u64)>>,
    /// 会话级短期话题词缓存（仅内存，不落盘，用于增强连续聊天时的半句预测）。
    session_topics: RwLock<std::collections::VecDeque<String>>,
    /// 可选云/端自配 LLM 候选重排开关（原子快速路径，默认 false，零锁开销）。
    cloud_rerank_enabled: AtomicBool,
    /// 可选云/端自配 LLM 候选重排配置（用户自配端点与模型，默认关闭）。
    cloud_rerank_cfg: RwLock<cloud_rerank::CloudRerankConfig>,
    /// 可选云/端自配 LLM 候选重排客户端（带缓存与 200 ms 硬超时）。
    cloud_reranker: cloud_rerank::CloudReranker,
}

impl Engine {
    pub fn new(lexicon: Arc<dyn Lexicon>, lm: Arc<dyn LanguageModel>) -> Self {
        let merged = Arc::new(UserLexicon::new(lexicon.clone()));
        let ranker = match crate::rank::GbdtModel::builtin() {
            Some(gbdt) => LinearRanker::default().with_ltr(Arc::new(gbdt), 1.0),
            None => LinearRanker::default(),
        };
        Self {
            base_lexicon: lexicon,
            lexicon: merged,
            general_lm: lm.clone(),
            lm: RwLock::new(lm),
            ranker: Arc::new(ranker),
            config: RwLock::new(EngineConfig::default()),
            history: RwLock::new(HashMap::new()),
            context: RwLock::new(String::new()),
            right_context: RwLock::new(String::new()),
            pairs: RwLock::new(UserPairs::default()),
            last_word: RwLock::new(String::new()),
            last_words: RwLock::new(HashMap::new()),
            converter: RwLock::new(Arc::new(Converter::new())),
            english: RwLock::new(Arc::new(HashMap::new())),
            english_sorted: RwLock::new(Arc::new(Vec::new())),
            nnlm: RwLock::new(None),
            wubi: RwLock::new(None),
            new_words: RwLock::new(HashMap::new()),
            forgotten: RwLock::new(HashMap::new()),
            user_english: RwLock::new(HashMap::new()),
            journal: Mutex::new(learn::Journal::default()),
            saver: saver::Saver::default(),
            spatial_keys: RwLock::new(Vec::new()),
            recent_demoted: RwLock::new(HashMap::new()),
            key_picks: RwLock::new(learn::KeyPicks::default()),
            rollbacks: RwLock::new(HashMap::new()),
            corrections: RwLock::new(learn::Corrections::default()),
            last_query_snapshot: RwLock::new(None),
            pending_correction: RwLock::new(None),
            session_topics: RwLock::new(std::collections::VecDeque::new()),
            cloud_rerank_enabled: AtomicBool::new(false),
            cloud_rerank_cfg: RwLock::new(cloud_rerank::CloudRerankConfig::default()),
            cloud_reranker: cloud_rerank::CloudReranker::new(),
        }
    }

    /// 配置可选云/端自配 LLM 候选重排（默认关闭；用户主动配置 OpenAI 兼容端点后按硬超时生效）。
    pub fn set_cloud_rerank_config(&self, cfg: cloud_rerank::CloudRerankConfig) {
        let active = cfg.is_active();
        if let Ok(mut slot) = self.cloud_rerank_cfg.write() {
            *slot = cfg;
        }
        self.cloud_rerank_enabled.store(active, Ordering::Release);
        self.cloud_reranker.clear_cache();
    }

    /// 读取当前可选 LLM 候选重排配置。
    pub fn cloud_rerank_config(&self) -> cloud_rerank::CloudRerankConfig {
        self.cloud_rerank_cfg
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 设置当前输入的手机触屏空间备选键（每位置最多 2 个 `(小写邻键, 代价千分比)`）。
    pub fn set_spatial_keys(&self, keys: Vec<Vec<(u8, u16)>>) {
        if let Ok(mut slot) = self.spatial_keys.write() {
            *slot = keys;
        }
    }

    /// 清空当前触屏空间备选键（提交、重置或切换输入时调用）。
    pub fn clear_spatial_keys(&self) {
        if let Ok(mut slot) = self.spatial_keys.write() {
            slot.clear();
        }
    }

    /// 记录一次「上屏后立刻退格」负反馈：短期内（90 秒）重打同一拼音时将该错误候选降权。
    pub fn record_backspace_rejection(&self, pinyin: &str, text: &str) {
        self.record_backspace_rejection_at(pinyin, text, now_ms());
    }

    /// 带时间戳的 [`Engine::record_backspace_rejection`]（便于单测与回放）。
    pub fn record_backspace_rejection_at(&self, pinyin: &str, text: &str, at_ms: u64) {
        let key = pinyin.trim().to_ascii_lowercase();
        let plain = self.lexicon_form(text.trim());
        if key.is_empty() || plain.is_empty() {
            return;
        }
        if let Ok(mut map) = self.recent_demoted.write() {
            if map.len() >= 32 {
                map.retain(|_, (_, ts)| at_ms.saturating_sub(*ts) <= BACKSPACE_DEMOTE_TTL_MS);
            }
            map.insert(key.clone(), (plain.clone(), at_ms));
        }
        if !plain.is_ascii() {
            if let Ok(mut pending) = self.pending_correction.write() {
                *pending = Some((key.clone(), plain.clone(), at_ms));
            }
            let mut changes = Vec::new();
            // 仅当被拒词本来就是用户学过的词（或有键映射）时，立刻衰减其历史热度并记回滚；
            // 未学过的系统常用单字（如「是」）偶发退格只走 90 秒临时 recent_demoted，不永久降权。
            let mut had_learned = false;
            if let Ok(mut history) = self.history.write() {
                if let Some(before) = history.get(&plain).copied() {
                    had_learned = true;
                    let next = learn::decayed(before, at_ms) * 0.5;
                    let after = (next >= learn::PRUNE_HEAT).then_some(HistoryEntry {
                        count: next,
                        last_used_ms: at_ms,
                    });
                    match after {
                        Some(e) => {
                            history.insert(plain.clone(), e);
                        }
                        None => {
                            history.remove(&plain);
                        }
                    }
                    changes.push(learn::Change::Word {
                        word: plain.clone(),
                        before: Some(before),
                        after,
                    });
                }
            }
            if let Ok(mut kp) = self.key_picks.write() {
                if let Some(ch) = kp.decay_word(&key, &plain, 0.35, at_ms) {
                    had_learned = true;
                    changes.push(ch);
                }
            }
            if had_learned {
                if let Ok(mut rb) = self.rollbacks.write() {
                    let before = rb.get(&plain).copied();
                    let after = learn::bumped(before, at_ms);
                    rb.insert(plain.clone(), after);
                    changes.push(learn::Change::Rollback {
                        word: plain,
                        before,
                        after: Some(after),
                    });
                }
            }
            if !changes.is_empty() {
                self.journal(changes);
            }
        }
    }

    /// 清空会话级短期话题词缓存（切换应用或主动重置上下文时可调用）。
    pub fn clear_session_topics(&self) {
        if let Ok(mut q) = self.session_topics.write() {
            q.clear();
        }
    }

    /// 清空最近一次查询快照（密码框 NO_LEARN、回车上屏明文或切换会话时调用，防止明文密码残留）。
    pub fn clear_query_snapshot(&self) {
        if let Ok(mut slot) = self.last_query_snapshot.write() {
            *slot = None;
        }
    }

    /// 将刚选中的多字词记入内存级会话话题词缓存（最多 28 条，不落盘）。
    fn push_session_topic_words(&self, word: &str) {
        let mut to_push: Vec<String> = Vec::new();
        if let Ok(lw) = self.last_words.read() {
            if let Some(parts) = lw.get(word) {
                for p in parts {
                    let n = p.chars().count();
                    if (2..=6).contains(&n) && associable(p) {
                        to_push.push(p.clone());
                    }
                }
            }
        }
        if to_push.is_empty() {
            let n = word.chars().count();
            if (2..=6).contains(&n) && associable(word) {
                to_push.push(word.to_string());
            }
        }
        if to_push.is_empty() {
            return;
        }
        if let Ok(mut q) = self.session_topics.write() {
            for item in to_push {
                if let Some(pos) = q.iter().position(|x| x == &item) {
                    q.remove(pos);
                }
                q.push_back(item);
                while q.len() > SESSION_TOPIC_CAP {
                    q.pop_front();
                }
            }
        }
    }

    /// 对最近被退格撤回的错误候选降权（排到后面，避免重打同一串拼音时反复给出同一错词）。
    fn apply_backspace_demotions(
        &self,
        normalized: &str,
        at_ms: u64,
        candidates: &mut Vec<Candidate>,
    ) {
        let key = normalized.trim().to_ascii_lowercase();
        if key.is_empty() || candidates.len() < 2 {
            return;
        }
        let demoted = self.recent_demoted.read().ok().and_then(|m| {
            m.get(&key)
                .filter(|(_, ts)| at_ms.saturating_sub(*ts) <= BACKSPACE_DEMOTE_TTL_MS)
                .map(|(t, _)| t.clone())
        });
        let Some(demoted) = demoted else {
            return;
        };
        let Some(idx) = candidates
            .iter()
            .position(|c| !is_raw_candidate(c) && (c.text == demoted || self.lexicon_form(&c.text) == demoted))
        else {
            return;
        };
        let target = candidates
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != idx && !is_raw_candidate(c))
            .map(|(_, c)| c.score)
            .fold(f64::NEG_INFINITY, f64::max);
        if !target.is_finite() {
            return;
        }
        let mut item = candidates.remove(idx);
        item.score = (item.score - 6.0).min(target - 0.5);
        item.features.history_use_count = 0.0;
        let insert_at = candidates
            .iter()
            .position(|c| c.score < item.score)
            .unwrap_or(candidates.len());
        candidates.insert(insert_at, item);
    }

    /// 加载微信输入法的字级神经语言模型（`nlrgpt2_nnlm.bin`），返回字表大小。
    /// 模型不随 WowType 分发，见 `docs/DATA.md`。
    pub fn load_nnlm<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let model = nnlm::Nnlm::load(path)?;
        let size = model.vocab_size();
        self.set_nnlm(Some(Arc::new(model)));
        Ok(size)
    }

    pub fn set_nnlm(&self, model: Option<Arc<nnlm::Nnlm>>) {
        if let Ok(mut slot) = self.nnlm.write() {
            *slot = model;
        }
    }

    /// 混上一个领域词级模型（用户拿自己的语料用 `wowtype-lmbuild` 训的），None 去掉。
    /// 再设一次是换掉上一个，不会一层层叠着混。权重是 [`lm::DOMAIN_LM_WEIGHT`]。
    pub fn set_domain_lm(&self, model: Option<Arc<dyn LanguageModel>>) {
        let next: Arc<dyn LanguageModel> = match model {
            Some(domain) => Arc::new(lm::MixedLm::new(
                self.general_lm.clone(),
                domain,
                lm::DOMAIN_LM_WEIGHT,
            )),
            None => self.general_lm.clone(),
        };
        let mut guard = self.lm.write().unwrap_or_else(|e| e.into_inner());
        *guard = next;
    }

    pub fn has_nnlm(&self) -> bool {
        self.nnlm.read().map(|m| m.is_some()).unwrap_or(false)
    }

    /// 设置光标前的文本（上一次上屏的内容）。
    pub fn set_context(&self, text: &str) {
        if let Ok(mut slot) = self.context.write() {
            slot.clear();
            slot.push_str(text);
        }
    }

    pub fn context(&self) -> String {
        self.context.read().map(|s| s.clone()).unwrap_or_default()
    }

    /// 设置光标后的文本（右文），用于句子中间输入时的双向上下文评估。
    pub fn set_right_context(&self, text: &str) {
        if let Ok(mut slot) = self.right_context.write() {
            slot.clear();
            slot.push_str(text);
        }
    }

    pub fn right_context(&self) -> String {
        self.right_context
            .read()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// 记录一次选词，用于历史特征。时间戳取当前时间。
    pub fn record_selection(&self, word: &str) {
        self.record_selection_at(word, now_ms());
    }

    /// 记录选词；当同一个词选够次数后自动加入用户词库。
    ///
    /// pinyin 是这次上屏时输入的拼音（用于生成用户词条）。词库里已有的词也会被
    /// 加成用户词——这等价于「记住用户的偏好」，不会覆盖原词条。
    /// 「选够次数」看的是衰减后的热度（[`learn::decayed`]），很久以前零零散散选过几次的不算。
    /// 是候选新词（[`Engine::record_composed_word`] 第一次拼出来的）时，这是第二次用，也收进去。
    pub fn record_selection_with_pinyin(&self, word: &str, pinyin: Option<&str>) {
        self.record_selection_with_pinyin_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_selection_with_pinyin`]。
    pub fn record_selection_with_pinyin_at(&self, word: &str, pinyin: Option<&str>, at_ms: u64) {
        self.record_selection_reading(None, word, pinyin, at_ms, true, true);
    }

    /// 记录显式绑定到原始输入串（如简拼 `xzy`、混拼 `woxchifan`、T9 `582`）的选词。
    pub fn record_selection_for_input_at(
        &self,
        raw_input: Option<&str>,
        word: &str,
        pinyin: Option<&str>,
        at_ms: u64,
    ) {
        self.record_selection_reading(raw_input, word, pinyin, at_ms, false, true);
    }

    pub(crate) fn record_candidate_selection_for_input(
        &self,
        raw_input: &str,
        word: &str,
        pinyin: &str,
    ) {
        let raw = (!raw_input.trim().is_empty()).then_some(raw_input);
        self.record_selection_reading(raw, word, Some(pinyin), now_ms(), false, true);
    }

    fn record_selection_reading(
        &self,
        raw_input: Option<&str>,
        word: &str,
        pinyin: Option<&str>,
        at_ms: u64,
        legacy_shuangpin: bool,
        allow_snapshot: bool,
    ) {
        let word = &self.lexicon_form(word);
        self.push_session_topic_words(word);
        let heat = self.record_selection_at(word, at_ms);
        if let Some(reading) = pinyin.and_then(|p| learn::single_reading(word, p)) {
            self.record_reading(word, reading, at_ms);
        }
        // 解析本次选词对应的标准化输入键（显式传入优先，其次按需匹配最近一次查询快照）
        let snapshot = if allow_snapshot {
            self.last_query_snapshot
                .read()
                .ok()
                .and_then(|s| s.clone())
                .filter(|(_, _, ts)| at_ms.saturating_sub(*ts) <= SNAPSHOT_TTL_MS)
        } else {
            None
        };
        let cfg = self.config();
        let decoded_py_buf: Option<String> = pinyin
            .filter(|p| !p.trim().is_empty())
            .and_then(|p| {
                if legacy_shuangpin && cfg.shuangpin && !p.trim().contains(' ') {
                    Some(crate::shuangpin::to_full_pinyin(
                        cfg.shuangpin_scheme,
                        p.trim(),
                    ))
                } else {
                    None
                }
            });
        let normalized_pinyin: Option<&str> = match (&decoded_py_buf, pinyin.filter(|p| !p.trim().is_empty())) {
            (Some(s), _) => Some(s.as_str()),
            (None, Some(p)) => Some(p),
            (None, None) => None,
        };
        let effective_raw: Option<String> = raw_input
            .and_then(learn::normalize_pick_key)
            .or_else(|| {
                let (ref snap_key, ref snap_cands, _) = snapshot.as_ref()?;
                if snap_cands.iter().any(|c| c == word)
                    || normalized_pinyin.is_some_and(|py| raw_matches_pinyin_abbrev(snap_key, py))
                {
                    Some(snap_key.clone())
                } else {
                    None
                }
            });

        // 判断输入键是否为「需要单独记 k 行的非完整键」：
        // - 仅针对多字词（单字不写 k 行，避免只写不读占满配额）；
        // - 双拼模式下若键串正好解成该词完整双拼（2 键/音节），属于常规全双拼而非简拼，不写 k 行。
        let should_store_key_pick = |key: &str| -> bool {
            if word.is_ascii() || word.chars().count() < 2 || key.len() < 2 {
                return false;
            }
            if cfg.shuangpin {
                let decoded = crate::shuangpin::decode(cfg.shuangpin_scheme, key);
                if let Some(norm_py) = normalized_pinyin {
                    let target = norm_py
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_lowercase();
                    if decoded.iter().any(|d| d.pinyin.replace('\'', " ") == target) {
                        return false;
                    }
                }
            }
            let joined_py = normalized_pinyin
                .map(|p| p.split_whitespace().collect::<String>().to_ascii_lowercase());
            let pinyin_is_jianpin = normalized_pinyin.is_some_and(|p| {
                p.split_whitespace()
                    .any(|s| crate::syllable::syllable_from_bytes(s.as_bytes()).is_none())
            });
            pinyin_is_jianpin || joined_py.as_deref() != Some(key)
        };

        // 1. 简拼/混拼/前缀补全/T9 键映射置顶
        if let Some(ref key) = effective_raw {
            if should_store_key_pick(key) {
                if let Ok(mut kp) = self.key_picks.write() {
                    if let Some(ch) = kp.learn(key, word, at_ms) {
                        drop(kp);
                        self.journal(vec![ch]);
                    }
                }
            }
        }

        // 2. 跳过首位检测 -> 累计 `user_word_rollback_score` 回滚惩罚、清除反向持久化纠偏；当前选中的词快速减轻回滚惩罚。
        //    注意：先在 rollbacks 写锁之外读 history 判断单字是否已学过，避免持有 rollbacks 写锁时再读 history 引发 AB-BA 死锁。
        if !word.is_ascii() {
            let skipped_top0: Option<String> = snapshot.as_ref().and_then(|(snap_key, snap_cands, _)| {
                if effective_raw.as_deref() != Some(snap_key.as_str()) {
                    return None;
                }
                let top0 = snap_cands.first()?;
                if top0 == word || top0.is_ascii() {
                    return None;
                }
                Some(top0.clone())
            });
            // 仅对多字词或已在 history 中学过的单字写入 rollbacks 惩罚，防止单次跳过未学过的高频单字（如「的」）写 r 惩罚
            let top0_penalizable = skipped_top0.as_ref().is_some_and(|top0| {
                top0.chars().count() >= 2
                    || self
                        .history
                        .read()
                        .is_ok_and(|h| h.contains_key(top0.as_str()))
            });
            let mut rb_changes = Vec::new();
            if let Ok(mut rb) = self.rollbacks.write() {
                if let Some(before) = rb.get(word.as_str()).copied() {
                    let next = learn::decayed(before, at_ms) * 0.4;
                    let after = (next >= learn::PRUNE_HEAT).then_some(HistoryEntry {
                        count: next,
                        last_used_ms: at_ms,
                    });
                    match after {
                        Some(e) => {
                            rb.insert(word.clone(), e);
                        }
                        None => {
                            rb.remove(word.as_str());
                        }
                    }
                    rb_changes.push(learn::Change::Rollback {
                        word: word.clone(),
                        before: Some(before),
                        after,
                    });
                }
                if top0_penalizable {
                    if let Some(ref top0) = skipped_top0 {
                        let before = rb.get(top0).copied();
                        let after = learn::bumped(before, at_ms);
                        rb.insert(top0.clone(), after);
                        rb_changes.push(learn::Change::Rollback {
                            word: top0.clone(),
                            before,
                            after: Some(after),
                        });
                    }
                }
            }
            // 用户主动跳过首位 top0 而改选 word：若存在 `word -> top0` 的持久化纠偏，立即撤销，
            // 防止旧纠偏死锁首位、导致多次选回原词仍不生效。
            if let Some(ref top0) = skipped_top0 {
                if let Ok(mut corr) = self.corrections.write() {
                    if let Some(before) = corr.get(word, top0) {
                        corr.set(word, top0, None);
                        rb_changes.push(learn::Change::Correction {
                            wrong: word.clone(),
                            right: top0.clone(),
                            before: Some(before),
                            after: None,
                        });
                    }
                }
            }
            if allow_snapshot {
                self.clear_query_snapshot();
            }
            if !rb_changes.is_empty() {
                self.journal(rb_changes);
            }
        }

        // 3. 退格改选持久化纠偏（30 秒内退格拒绝 wrong 后针对同一编码/同音/1 处编辑距离重打改选 right）
        //    注意：仅针对多字词写入持久化 `c` 行并继承错词热度；同音单字（如 的/得/地、他/她/它）改选多为语境切换，
        //    只保留 90 秒短时退格降权与普通回滚，不写入永久全局单字纠偏，避免一次退格劫持「de → 的」首位。
        if !word.is_ascii() {
            let pending = self
                .pending_correction
                .write()
                .ok()
                .and_then(|mut slot| {
                    let matched = slot.as_ref().is_some_and(|(pkey, wrong, ts)| {
                        if at_ms.saturating_sub(*ts) > CORRECTION_WINDOW_MS || wrong == word {
                            return false;
                        }
                        let exact_or_abbrev = effective_raw.as_deref() == Some(pkey.as_str())
                            || normalized_pinyin
                                .is_some_and(|py| raw_matches_pinyin_abbrev(pkey, py));
                        let typo_retype = effective_raw.as_deref().is_some_and(|k| {
                            wrong.chars().count() == word.chars().count()
                                && edit_distance_le_1(k, pkey)
                        });
                        exact_or_abbrev || typo_retype
                    });
                    if matched {
                        slot.take()
                    } else {
                        None
                    }
                });
            if let Some((pkey, wrong, _)) = pending {
                let is_multi_char_pair =
                    wrong.chars().count() >= 2 && word.chars().count() >= 2;
                let mut corr_changes = Vec::new();
                if is_multi_char_pair {
                    if let Ok(mut corr) = self.corrections.write() {
                        corr_changes.extend(corr.learn(&wrong, word, at_ms));
                    }
                }
                if let Ok(mut rb) = self.rollbacks.write() {
                    let before = rb.get(&wrong).copied();
                    let after = learn::bumped(before, at_ms);
                    rb.insert(wrong.clone(), after);
                    corr_changes.push(learn::Change::Rollback {
                        word: wrong.clone(),
                        before,
                        after: Some(after),
                    });
                }
                // 仅多字词纠偏时确保改选后的正确词热度至少压过错词，避免单字（如「的」高热度）被灌给「得」
                if is_multi_char_pair {
                    if let Ok(mut history) = self.history.write() {
                        let wrong_heat = history
                            .get(&wrong)
                            .map_or(0.0, |e| learn::decayed(*e, at_ms));
                        let cur = history.get(word.as_str()).copied();
                        let cur_heat = cur.map_or(0.0, |e| learn::decayed(e, at_ms));
                        let target_heat = (wrong_heat + 1.0).max(cur_heat);
                        if target_heat > cur_heat + 1e-6 {
                            let after = HistoryEntry {
                                count: target_heat,
                                last_used_ms: at_ms,
                            };
                            history.insert(word.clone(), after);
                            corr_changes.push(learn::Change::Word {
                                word: word.clone(),
                                before: cur,
                                after: Some(after),
                            });
                        }
                    }
                }
                // 仅当 pkey 确实与当前改选词的读音匹配时，才把该词绑定到 pkey 的 k 行
                let pkey_matches_word = effective_raw.as_deref() == Some(pkey.as_str())
                    || normalized_pinyin.is_some_and(|py| raw_matches_pinyin_abbrev(&pkey, py));
                if pkey_matches_word && should_store_key_pick(&pkey) {
                    if let Ok(mut kp) = self.key_picks.write() {
                        if let Some(ch) = kp.learn(&pkey, word, at_ms) {
                            corr_changes.push(ch);
                        }
                    }
                }
                if !corr_changes.is_empty() {
                    self.journal(corr_changes);
                }
            }
        }

        if !cfg.auto_learn || word.is_empty() {
            return;
        }
        let Some(pinyin) = normalized_pinyin else {
            return;
        };
        let threshold = f64::from(cfg.auto_learn_threshold.max(1));
        if reached(heat, threshold) {
            self.add_learned_word(word, pinyin, heat);
        } else if self.take_new_word(word, at_ms) {
            self.add_learned_word(word, pinyin, heat.max(threshold));
        }
        // 4. 长句自动拆子词：从 >4 字整句中提取未收录的 2~4 字完整新词进入候选新词/用户词库
        if word.chars().count() > COMPOSED_WORD_MAX_CHARS {
            self.learn_sentence_subphrases(word, pinyin, at_ms);
        }
    }

    /// 从整句上屏结果中自动拆出词库未收录的 2..=4 字完整子词（如「今天去星澜阁吃饭」中的「星澜阁」）：
    /// 第 1 次出现记入 `new_words`（30 天有效），第 2 次在另一句或单打出现时直接收进用户词库。
    fn learn_sentence_subphrases(&self, sentence: &str, pinyin: &str, at_ms: u64) {
        let chars: Vec<char> = sentence.chars().collect();
        let syls: Vec<&str> = pinyin.split_whitespace().collect();
        if chars.len() <= COMPOSED_WORD_MAX_CHARS
            || chars.len() != syls.len()
            || !chars.iter().all(|c| !c.is_ascii() && c.is_alphanumeric())
            || !syls
                .iter()
                .all(|s| crate::syllable::syllable_from_bytes(s.as_bytes()).is_some())
        {
            return;
        }
        // 优先贪心匹配词库中已有的多字词（2..=4 字），未覆盖到的连续单字片段视为潜在新专名/新短语
        let n = chars.len();
        let mut covered = vec![false; n];
        let mut i = 0;
        while i < n {
            let mut matched_len = 0usize;
            for len in (2..=4.min(n - i)).rev() {
                let sub: String = chars[i..i + len].iter().collect();
                let sub_py = syls[i..i + len].join(" ");
                if self.exact_word_in_lexicon(&sub, &sub_py) {
                    matched_len = len;
                    break;
                }
            }
            if matched_len >= 2 {
                for slot in &mut covered[i..i + matched_len] {
                    *slot = true;
                }
                i += matched_len;
            } else {
                i += 1;
            }
        }
        let threshold = f64::from(self.config().auto_learn_threshold.max(1));
        let mut pos = 0;
        while pos < n {
            if covered[pos] {
                pos += 1;
                continue;
            }
            let start = pos;
            while pos < n && !covered[pos] {
                pos += 1;
            }
            // 修剪首尾常见虚词/助词（如「今天|去|星澜阁|吃饭」去掉开头单字「去」）
            let mut s = start;
            let mut e = pos;
            while s < e && is_subphrase_boundary_stop(chars[s]) {
                s += 1;
            }
            while e > s && is_subphrase_boundary_stop(chars[e - 1]) {
                e -= 1;
            }
            let span_len = e - s;
            if !(2..=COMPOSED_WORD_MAX_CHARS).contains(&span_len) {
                continue;
            }
            let sub_word: String = chars[s..e].iter().collect();
            let sub_py = syls[s..e].join(" ");
            if self.lexicon.entry(&sub_word).is_some()
                || self.exact_word_in_lexicon(&sub_word, &sub_py)
            {
                continue;
            }
            if self.take_new_word(&sub_word, at_ms) {
                self.add_learned_word(&sub_word, &sub_py, threshold);
            } else if let Ok(mut new_words) = self.new_words.write() {
                let before = new_words.get(&sub_word).cloned();
                let after = learn::NewWord {
                    pinyin: sub_py,
                    at_ms,
                };
                new_words.insert(sub_word.clone(), after.clone());
                drop(new_words);
                self.journal(vec![learn::Change::NewWord {
                    word: sub_word,
                    before,
                    after: Some(after),
                }]);
            }
        }
    }

    fn exact_word_freq_in_lexicon(&self, word: &str, space_pinyin: &str) -> Option<f64> {
        let mut queries = Vec::new();
        for s in space_pinyin.split_whitespace() {
            let syl = crate::syllable::syllable_from_bytes(s.as_bytes())?;
            queries.push(SyllableQuery::Full {
                id: syl.id,
                erhua: false,
            });
        }
        if queries.is_empty() {
            return None;
        }
        self.lexicon
            .lookup_common(&queries)
            .into_iter()
            .filter(|e| e.word == word)
            .map(|e| e.freq)
            .reduce(f64::max)
    }

    fn exact_word_in_lexicon(&self, word: &str, space_pinyin: &str) -> bool {
        self.exact_word_freq_in_lexicon(word, space_pinyin).is_some()
    }

    /// 单字另按读音记一次热度（[`learn::reading_key`]，#318）。[`Engine::record_selection_at`] 已经按字记过了。
    ///
    /// 这个字第一次按读音记时，按字攒下的热度（升级前学的，连这一次）都算在这次的读音上：
    /// 多半就是常打的那个读音，「或」以前选过的不会因为升级清零。
    fn record_reading(&self, word: &str, reading: &str, at_ms: u64) {
        let Ok(mut history) = self.history.write() else {
            return;
        };
        let marker = learn::reading_marker(word);
        let key = learn::reading_key(word, reading);
        let first = !history.contains_key(&marker);
        let mut changes = Vec::new();
        for key in [marker, key] {
            let before = history.get(&key).copied();
            let after = match (first, history.get(word).copied()) {
                (true, Some(all)) => all,
                _ => learn::bumped(before, at_ms),
            };
            history.insert(key.clone(), after);
            changes.push(learn::Change::Word {
                word: key,
                before,
                after: Some(after),
            });
        }
        drop(history);
        self.journal(changes);
    }

    /// 学到的词收进用户词库。heat 是选用热度，决定频次。
    ///
    /// 对齐微信输入法策略：单字只记在选字历史（`history.tsv` + 读音热度）中，由 `promote_picked`
    /// 控制单字排序，不自动写入用户词库 `user.tsv`，避免冷僻单字获得高词频后干扰整句束搜索拼接。
    fn add_learned_word(&self, word: &str, pinyin: &str, heat: f64) {
        if pinyin.trim().is_empty() || word.chars().count() < 2 {
            return;
        }
        // 频次随选用次数增长但有上限，避免用户词压过通用高频词
        let freq = (1000.0 * heat.round().max(1.0)).min(50_000.0);
        let before = self.lexicon.entry(word);
        if self.lexicon.add(pinyin, word, freq).is_ok() {
            self.journal(vec![learn::Change::UserWord {
                word: word.to_string(),
                before,
                after: self.lexicon.entry(word),
            }]);
        }
    }

    /// 用户分几次选出来、拼成的一个词（最多 [`COMPOSED_WORD_MAX_CHARS`] 个字）（「霜」「频」「阁」→ 霜频阁）：
    /// 记一次选词；第一次只记成「候选新词」，[`learn::NEW_WORD_TTL_MS`]（30 天）里再用一次（再这样拼出来，
    /// 或者直接选了它）才收进用户词库，不用等选够 [`EngineConfig::auto_learn_threshold`] 次。
    ///
    /// 用户特意一段一段挑出来的，多半就是想要这个词；可一次就收的话，挑错一个字（「你好事竣」）
    /// 也成了用户词，所以要第二次确认。一次就打出来的整句不走这里，还是按次数学。
    /// 反馈见 https://x.com/so1v3/status/2120415675969896729
    pub fn record_composed_word(&self, word: &str, pinyin: &str) {
        self.record_composed_word_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_composed_word`]。
    pub fn record_composed_word_at(&self, word: &str, pinyin: &str, at_ms: u64) {
        let word = &self.lexicon_form(word);
        // 超过四个字的多半是先选句首词、再选剩下的长句，不是要造的词：照常按次数学并提取子词（不借用残留查询快照）
        if word.chars().count() > COMPOSED_WORD_MAX_CHARS {
            self.record_selection_reading(None, word, Some(pinyin), at_ms, false, false);
            return;
        }
        let heat = self.record_selection_at(word, at_ms);
        let cfg = self.config();
        if !cfg.auto_learn || word.is_empty() || pinyin.trim().is_empty() {
            return;
        }
        // 收的时候至少给到「选够次数」那一档的频次，下次一打就排前面
        let threshold = f64::from(cfg.auto_learn_threshold.max(1));
        if self.lexicon.entry(word).is_some()
            || reached(heat, threshold)
            || self.take_new_word(word, at_ms)
        {
            self.add_learned_word(word, pinyin, heat.max(threshold));
            return;
        }
        let Ok(mut new_words) = self.new_words.write() else {
            return;
        };
        let before = new_words.get(word.as_str()).cloned();
        let after = learn::NewWord {
            pinyin: pinyin.trim().to_string(),
            at_ms,
        };
        new_words.insert(word.clone(), after.clone());
        drop(new_words);
        self.journal(vec![learn::Change::NewWord {
            word: word.clone(),
            before,
            after: Some(after),
        }]);
    }

    /// word 是候选新词：从候选新词里拿掉（第二次用了，要么收进用户词库，要么过期了重新算），
    /// 没过期时返回 true。
    fn take_new_word(&self, word: &str, at_ms: u64) -> bool {
        let Ok(mut new_words) = self.new_words.write() else {
            return false;
        };
        let Some(seen) = new_words.remove(word) else {
            return false;
        };
        drop(new_words);
        let fresh = at_ms.saturating_sub(seen.at_ms) <= learn::NEW_WORD_TTL_MS;
        self.journal(vec![learn::Change::NewWord {
            word: word.to_string(),
            before: Some(seen),
            after: None,
        }]);
        fresh
    }

    /// 是不是还在等第二次的候选新词。
    pub fn is_new_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        self.new_words.read().is_ok_and(|n| n.contains_key(&word))
    }

    /// 从候选框里选了英文原串（`Verah`）：记一次选用，选够
    /// [`ENGLISH_AUTO_LEARN_THRESHOLD`]（显式点选 1 次）就收下，以后打 `verah` 能还原成 `Verah`
    /// 并排到首选（见 [`Engine::learned_english`]）。
    ///
    /// 只认纯 ASCII 字母、长度 2~32 的串。回车上屏的原始字母串不走这里（[`crate::session`]
    /// 只在上屏时传空拼音），终端里中文模式下打的密码不会因此进 history.tsv。
    /// 返回这次以后的热度；不是英文原串或关掉了自动学习时是 0。
    pub fn record_english_selection(&self, word: &str) -> f64 {
        self.record_english_selection_at(word, now_ms())
    }

    fn english_learn_threshold(&self, word: &str) -> f64 {
        let has_upper = word.bytes().any(|b| b.is_ascii_uppercase());
        if has_upper || (word.len() >= 4 && !self.is_plain_pinyin(word)) {
            ENGLISH_AUTO_LEARN_THRESHOLD
        } else {
            ENGLISH_SHORT_OR_PINYIN_LEARN_THRESHOLD
        }
    }

    fn is_learned_english_active(w: &learn::EnglishWord, at_ms: u64) -> bool {
        w.learned && learn::decayed(w.entry, at_ms) >= learn::MIN_PICK_HEAT
    }

    /// 带时间戳的 [`Engine::record_english_selection`]。
    pub fn record_english_selection_at(&self, word: &str, at_ms: u64) -> f64 {
        let Some(key) = learn::english_word_key(word) else {
            return 0.0;
        };
        if !self.config().auto_learn {
            return 0.0;
        }
        let threshold = self.english_learn_threshold(word);
        let Ok(mut english) = self.user_english.write() else {
            return 0.0;
        };
        let before = english.get(&key).cloned();
        let entry = learn::bumped(before.as_ref().map(|w| w.entry), at_ms);
        let heat = entry.count;
        let learned = before
            .as_ref()
            .is_some_and(|w| Self::is_learned_english_active(w, at_ms))
            || reached(heat, threshold);
        let after = learn::EnglishWord {
            text: word.to_string(),
            entry,
            learned,
        };
        english.insert(key.clone(), after.clone());
        drop(english);
        self.journal(vec![learn::Change::EnglishWord {
            key,
            before,
            after: Some(after),
        }]);
        heat
    }

    /// 用户从候选框里选过、已经收下且仍在衰减有效热度内的英文原串写法。
    pub fn learned_english(&self, input: &str) -> Option<String> {
        self.learned_english_at(input, now_ms())
    }

    /// 带时间戳的 [`Engine::learned_english`]。
    pub fn learned_english_at(&self, input: &str, at_ms: u64) -> Option<String> {
        let key = learn::english_word_key(input)?;
        self.user_english
            .read()
            .ok()?
            .get(&key)
            .filter(|w| Self::is_learned_english_active(w, at_ms))
            .map(|w| w.text.clone())
    }

    /// 带时间戳的选词记录（方便测试），返回这次以后的热度。
    ///
    /// 记两样：这个词的热度，和它跟前后词的搭配（见 [`learn`]）。改了什么记进学习日志，
    /// [`Engine::undo_learning`] 能退回去。
    pub fn record_selection_at(&self, word: &str, at_ms: u64) -> f64 {
        if word.is_empty() {
            return 0.0;
        }
        let word = &self.lexicon_form(word);
        let mut changes = Vec::new();
        let mut heat = 0.0;
        if let Ok(mut history) = self.history.write() {
            // 先按时间衰减再加 1：很久以前用得多的词不会一直顶着
            let before = history.get(word.as_str()).copied();
            let after = learn::bumped(before, at_ms);
            heat = after.count;
            history.insert(word.to_string(), after);
            changes.push(learn::Change::Word {
                word: word.to_string(),
                before,
                after: Some(after),
            });
        }
        // 这个候选是哪几个词拼的（整句「我发给你」= 我 | 发给 | 你）
        let words: Vec<String> = self
            .last_words
            .read()
            .ok()
            .and_then(|m| m.get(word).cloned())
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| vec![word.to_string()]);
        let start = self.start_word();
        if let Ok(mut pairs) = self.pairs.write() {
            if let Some(prev) = &start {
                changes.extend(pairs.learn(prev, &words[0], at_ms));
            }
            for pair in words.windows(2) {
                changes.extend(pairs.learn(&pair[0], &pair[1], at_ms));
            }
        }
        if let (Ok(mut last), Some(tail)) = (self.last_word.write(), words.last()) {
            if *last != *tail {
                changes.push(learn::Change::LastWord {
                    before: std::mem::replace(&mut *last, tail.clone()),
                    after: tail.clone(),
                });
            }
        }
        self.journal(changes);
        heat
    }

    fn journal(&self, changes: Vec<learn::Change>) {
        if let Ok(mut journal) = self.journal.lock() {
            for change in changes {
                journal.push(change);
            }
        }
    }

    /// 学习日志的位置：学习前后各取一次，[`Engine::undo_learning`] 拿这两个数退回中间学到的。
    pub fn learn_mark(&self) -> u64 {
        self.journal.lock().map(|j| j.mark()).unwrap_or(0)
    }

    /// 撤销 [start, end)（[`Engine::learn_mark`] 取的）之间学到的东西：选词热度、搭配、自动收进用户词库的词、
    /// 候选新词都回到学之前。只改回后来没再被改过的（别的输入框接着学了同一个词，那份不动）。
    /// 不重算：学的时候记下了改之前的值。start 已经挤出日志（隔了上千条改动）时什么也不做。
    /// 返回是不是真的退了什么。
    pub fn undo_learning(&self, start: u64, end: u64) -> bool {
        let Some(changes) = self.journal.lock().ok().and_then(|mut j| j.take(start, end)) else {
            return false;
        };
        let mut undone = false;
        for change in changes {
            undone |= self.revert(change);
        }
        undone
    }

    /// 把一条改动改回去（现在的值还是那次改成的才改）。
    fn revert(&self, change: learn::Change) -> bool {
        match change {
            learn::Change::Word { word, before, after } => {
                let Ok(mut history) = self.history.write() else {
                    return false;
                };
                if history.get(&word).copied() != after {
                    return false;
                }
                match before {
                    Some(entry) => history.insert(word, entry),
                    None => history.remove(&word),
                };
            }
            learn::Change::Pair {
                prev,
                cur,
                before,
                after,
            } => {
                let Ok(mut pairs) = self.pairs.write() else {
                    return false;
                };
                if pairs.get(&prev, &cur) != after {
                    return false;
                }
                pairs.set(&prev, &cur, before);
            }
            learn::Change::LastWord { before, after } => {
                let Ok(mut last) = self.last_word.write() else {
                    return false;
                };
                if *last != after {
                    return false;
                }
                *last = before;
            }
            learn::Change::UserWord { word, before, after } => {
                if self.lexicon.entry(&word) != after {
                    return false;
                }
                match before {
                    Some((pinyin, freq)) => {
                        let _ = self.lexicon.add(&pinyin, &word, freq);
                    }
                    None => {
                        self.lexicon.remove(&word);
                    }
                }
            }
            learn::Change::NewWord { word, before, after } => {
                let Ok(mut new_words) = self.new_words.write() else {
                    return false;
                };
                if new_words.get(&word) != after.as_ref() {
                    return false;
                }
                match before {
                    Some(seen) => new_words.insert(word, seen),
                    None => new_words.remove(&word),
                };
            }
            learn::Change::EnglishWord { key, before, after } => {
                let Ok(mut english) = self.user_english.write() else {
                    return false;
                };
                if english.get(&key) != after.as_ref() {
                    return false;
                }
                match before {
                    Some(word) => english.insert(key, word),
                    None => english.remove(&key),
                };
            }
            learn::Change::KeyPick {
                input,
                word,
                before,
                after,
            } => {
                let Ok(mut kp) = self.key_picks.write() else {
                    return false;
                };
                if kp.get(&input, &word) != after {
                    return false;
                }
                kp.set(&input, &word, before);
            }
            learn::Change::Rollback {
                word,
                before,
                after,
            } => {
                let Ok(mut rb) = self.rollbacks.write() else {
                    return false;
                };
                if rb.get(&word).copied() != after {
                    return false;
                }
                match before {
                    Some(entry) => rb.insert(word, entry),
                    None => rb.remove(&word),
                };
            }
            learn::Change::Correction {
                wrong,
                right,
                before,
                after,
            } => {
                let Ok(mut corr) = self.corrections.write() else {
                    return false;
                };
                if corr.get(&wrong, &right) != after {
                    return false;
                }
                corr.set(&wrong, &right, before);
            }
        }
        true
    }

    /// 光标前的最后一个词：上一次选的词，而且光标前的文本正好以它结尾
    /// （中间换了输入框、删了字，就不算）。
    fn start_word(&self) -> Option<String> {
        let last = self.last_word.read().ok()?.clone();
        if last.is_empty() {
            return None;
        }
        // 记的是词库里的写法，光标前是上屏的（开着繁体就是转换过的）字
        let shown = self.shown_text(&last);
        let context = self.context.read().ok()?;
        context.trim_end().ends_with(&shown).then_some(last)
    }

    /// 候选显示的字在词库里怎么写。开着繁体时候选是转换过的，学词、记热度和搭配、
    /// 忘词都得用转换前的写法：词库、热度、搭配都按它查，关掉繁体后学过的词也照样能用。
    /// 不是上一次 input() 的候选就原样返回。
    pub fn lexicon_form(&self, shown: &str) -> String {
        if self.config().traditional {
            if let Some(words) = self.last_words.read().ok().and_then(|m| m.get(shown).cloned()) {
                if !words.is_empty() {
                    return words.concat();
                }
            }
        }
        shown.to_string()
    }

    /// 词库里的写法在候选里显示成什么：开着繁体就转一次。
    pub(crate) fn shown_text(&self, text: &str) -> String {
        if !self.config().traditional {
            return text.to_string();
        }
        match self.converter.read() {
            Ok(conv) if !conv.is_empty() => conv.convert(text),
            _ => text.to_string(),
        }
    }

    /// 学到的搭配数。
    pub fn pair_count(&self) -> usize {
        self.pairs.read().map(|p| p.len()).unwrap_or(0)
    }

    /// 把用户输入习惯（词的热度、词搭配、候选新词、用户英文原串）存到 TSV。
    /// 热度已经衰减得几乎没有的不写。在调用的线程上写完才返回（要等 fsync）；
    /// 按键的线程上用 [`Engine::save_history_async`]。
    pub fn save_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        // 后台还排着、正在写的旧数据先写完，别等这次写好以后再盖上去
        self.saver.flush();
        let (history, pairs, new_words, forgotten, english, key_picks, rollbacks, corrections) =
            self.history_snapshot()?;
        let text = crate::learn::history_text_v2(
            &history,
            &pairs,
            &new_words,
            &forgotten,
            &english,
            &key_picks,
            &rollbacks,
            &corrections,
            now_ms(),
        );
        crate::fsutil::write_atomic(path.as_ref(), text.as_bytes())
    }

    /// 在后台存输入习惯：这里只在锁里抄一份，排成文字、写文件（两次 fsync）在存盘的线程上做。
    /// 连着几次还没写的合并成一次。[`Engine::save_wait`] 等写完。
    pub fn save_history_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let (history, pairs, new_words, forgotten, english, key_picks, rollbacks, corrections) =
            self.history_snapshot()?;
        let now = now_ms();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || {
                Ok(crate::learn::history_text_v2(
                    &history,
                    &pairs,
                    &new_words,
                    &forgotten,
                    &english,
                    &key_picks,
                    &rollbacks,
                    &corrections,
                    now,
                ))
            }),
        );
        Ok(())
    }

    /// 在后台存用户词库，见 [`Engine::save_history_async`]。
    pub fn save_user_dict_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let words = self.lexicon.words();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || Ok(crate::lexicon::user_dict_text(&words))),
        );
        Ok(())
    }

    /// 等后台存盘写完：timeout 是 None 时一直等（进程退出、换词库前），Some(0) 只看一眼。
    /// 写失败的原因只报一次。引擎释放时也会等写完。
    pub fn save_wait(&self, timeout: Option<std::time::Duration>) -> saver::SaveStatus {
        self.saver.wait(timeout)
    }

    /// 输入习惯的一份拷贝（在锁里抄，存盘用）。
    #[allow(clippy::type_complexity)]
    fn history_snapshot(
        &self,
    ) -> Result<(
        HashMap<String, HistoryEntry>,
        UserPairs,
        HashMap<String, learn::NewWord>,
        learn::Forgotten,
        HashMap<String, learn::EnglishWord>,
        learn::KeyPicks,
        HashMap<String, HistoryEntry>,
        learn::Corrections,
    )> {
        let history = self
            .history
            .read()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?
            .clone();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?
            .clone();
        let new_words = self
            .new_words
            .read()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?
            .clone();
        let forgotten = self
            .forgotten
            .read()
            .map_err(|_| anyhow::anyhow!("forgotten lock poisoned"))?
            .clone();
        let english = self
            .user_english
            .read()
            .map_err(|_| anyhow::anyhow!("english lock poisoned"))?
            .clone();
        let key_picks = self
            .key_picks
            .read()
            .map_err(|_| anyhow::anyhow!("key_picks lock poisoned"))?
            .clone();
        let rollbacks = self
            .rollbacks
            .read()
            .map_err(|_| anyhow::anyhow!("rollbacks lock poisoned"))?
            .clone();
        let corrections = self
            .corrections
            .read()
            .map_err(|_| anyhow::anyhow!("corrections lock poisoned"))?
            .clone();
        Ok((
            history,
            pairs,
            new_words,
            forgotten,
            english,
            key_picks,
            rollbacks,
            corrections,
        ))
    }

    /// 读回 [`Engine::save_history`] 存的输入习惯，返回条数。
    pub fn load_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let mut history = self
            .history
            .write()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?;
        let mut pairs = self
            .pairs
            .write()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        let mut new_words = self
            .new_words
            .write()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?;
        let mut forgotten = self
            .forgotten
            .write()
            .map_err(|_| anyhow::anyhow!("forgotten lock poisoned"))?;
        let mut english = self
            .user_english
            .write()
            .map_err(|_| anyhow::anyhow!("english lock poisoned"))?;
        let mut key_picks = self
            .key_picks
            .write()
            .map_err(|_| anyhow::anyhow!("key_picks lock poisoned"))?;
        let mut rollbacks = self
            .rollbacks
            .write()
            .map_err(|_| anyhow::anyhow!("rollbacks lock poisoned"))?;
        let mut corrections = self
            .corrections
            .write()
            .map_err(|_| anyhow::anyhow!("corrections lock poisoned"))?;
        let n = crate::learn::load_history_v2(
            path,
            &mut history,
            &mut pairs,
            &mut new_words,
            &mut forgotten,
            &mut english,
            &mut key_picks,
            &mut rollbacks,
            &mut corrections,
        )?;
        drop((
            history,
            pairs,
            new_words,
            forgotten,
            english,
            key_picks,
            rollbacks,
            corrections,
        ));
        // 别的进程忘掉的词：用户词库里的也去掉（用户词库没有时间，按忘掉的记录来）
        self.drop_forgotten_user_words();
        Ok(n)
    }

    /// 上次选这个词时的次数（衰减过、四舍五入），没选过是 0。
    pub fn history_count(&self, word: &str) -> u32 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| e.count.round() as u32))
            .unwrap_or(0)
    }

    /// 这个词 at_ms 时的选词热度（衰减到那时），没选过是 0。
    pub fn history_heat(&self, word: &str, at_ms: u64) -> f64 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| learn::decayed(*e, at_ms)))
            .unwrap_or(0.0)
    }

    fn update_config(&self, f: impl FnOnce(&mut EngineConfig)) {
        let mut guard = self.config.write().unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
    }

    pub fn with_config(mut self, config: EngineConfig) -> Self {
        self.config = RwLock::new(config);
        self
    }

    pub fn with_ranker(mut self, ranker: Arc<dyn Ranker>) -> Self {
        self.ranker = ranker;
        self
    }

    pub fn set_beam_size(&self, beam_size: usize) {
        self.update_config(|c| c.beam.beam_size = beam_size.max(1));
    }

    /// 开关模糊音。
    pub fn set_fuzzy(&self, on: bool) {
        self.update_config(|c| c.fuzzy = on);
    }

    /// 把模糊音索引先建好。模糊音打开或者兜底（默认开）都要用；不先建的话，第一次碰到
    /// 要查模糊音的输入时现建，会卡一下（55 万条约 0.2 秒）。载入词库的后台线程里调。
    pub fn prepare_fuzzy(&self) {
        self.base_lexicon.prepare_fuzzy();
    }

    /// 模糊音关着时的兜底（见 [`EngineConfig::fuzzy_fallback`]），默认开。
    pub fn set_fuzzy_fallback(&self, on: bool) {
        self.update_config(|c| c.fuzzy_fallback = on);
    }

    /// 设置打开的模糊音分组（`syllable::fuzzy::*` 位掩码）。不用重建索引。
    pub fn set_fuzzy_groups(&self, groups: u32) {
        self.update_config(|c| c.fuzzy_groups = groups & crate::syllable::fuzzy::ALL);
    }

    pub fn set_typo_correction(&self, on: bool) {
        self.update_config(|c| c.typo_correction = on);
    }

    /// 全拼走不通时是否试简拼（见 [`EngineConfig::jianpin_fallback`]），默认开。
    pub fn set_jianpin_fallback(&self, on: bool) {
        self.update_config(|c| c.jianpin_fallback = on);
    }

    /// 是否也出 CJK 扩展 B 区及以后的单字（默认不出，常见字体显示不了；通用规范汉字表里的照常）。
    pub fn set_rare_ext_chars(&self, on: bool) {
        self.update_config(|c| c.beam.rare_ext_chars = on);
    }

    /// 开关双拼。
    pub fn set_shuangpin(&self, on: bool) {
        self.update_config(|c| c.shuangpin = on);
    }

    /// 选双拼方案（不改开关）。
    pub fn set_shuangpin_scheme(&self, scheme: crate::shuangpin::Scheme) {
        self.update_config(|c| c.shuangpin_scheme = scheme);
    }

    /// 双拼的简拼开关（见 [`EngineConfig::shuangpin_abbrev`]）。
    pub fn set_shuangpin_abbrev(&self, on: bool) {
        self.update_config(|c| c.shuangpin_abbrev = on);
    }

    /// 双拼的简拼读法（每个键当一个声母）；开关关着、不全是声母时 None。
    fn shuangpin_abbrev_reading(&self, input: &str) -> Option<crate::shuangpin::Decoded> {
        let cfg = self.config();
        (cfg.shuangpin_abbrev && cfg.jianpin_fallback)
            .then(|| crate::shuangpin::abbrev(cfg.shuangpin_scheme, input))
            .flatten()
    }

    /// 编辑区里怎么显示还没选的输入：双拼翻成全拼（`vsgo` -> `zhong'guo`），全拼返回 None。
    /// 按双拼读不通、只能当简拼时显示简拼（`sm` -> `s'm`）。
    pub fn shuangpin_display(&self, input: &str) -> Option<String> {
        let cfg = self.config();
        if !cfg.shuangpin {
            return None;
        }
        let scheme = cfg.shuangpin_scheme;
        let decoded_empty = if cfg.fuzzy {
            crate::shuangpin::decode_fuzzy(scheme, input, cfg.fuzzy_groups).is_empty()
        } else {
            crate::shuangpin::decode(scheme, input).is_empty()
        };
        if decoded_empty {
            if let Some(abbrev) = self.shuangpin_abbrev_reading(input) {
                return Some(abbrev.pinyin);
            }
        }
        if cfg.fuzzy {
            Some(crate::shuangpin::display_fuzzy(
                scheme,
                input,
                cfg.fuzzy_groups,
            ))
        } else {
            Some(crate::shuangpin::display(scheme, input))
        }
    }

    /// 开关繁体输出。
    pub fn set_traditional(&self, on: bool) {
        self.update_config(|c| c.traditional = on);
    }

    /// 载入简繁映射表，返回条目数。
    /// 载入英文词表，返回词条数。
    ///
    /// 每行一个词；也直接接受 rime 的 en.dict.yaml（「上屏<TAB>编码」，
    /// 注释和 YAML 头会被跳过）。只收 2~32 个字母的编码。
    pub fn load_english<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let text = std::fs::read_to_string(path)?;
        Ok(self.load_english_str(&text))
    }

    /// 从字符串载入英文词表（追加），返回累计词条数。
    pub fn load_english_str(&self, text: &str) -> usize {
        let mut map: HashMap<String, String> = self
            .english
            .read()
            .map(|m| m.as_ref().clone())
            .unwrap_or_default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut cols = line.split('\t');
            let word = cols.next().unwrap_or("").trim();
            let code = cols.next().map(str::trim).unwrap_or(word);
            if code.len() < 2 || code.len() > 32 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            if word.is_empty() || !word.eq_ignore_ascii_case(code) {
                // 缩写（January<TAB>Jan）只认上屏与编码一致的条目
                continue;
            }
            let key = code.to_ascii_lowercase();
            match map.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(word.to_string());
                }
                Entry::Occupied(mut slot) => {
                    // 同一个词有大小写两种写法时，留全小写的（march 而不是 March）
                    if word.bytes().all(|b| !b.is_ascii_uppercase()) {
                        slot.insert(word.to_string());
                    }
                }
            }
        }
        let len = map.len();
        let mut sorted: Vec<(String, String)> = map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        if let Ok(mut slot) = self.english.write() {
            *slot = Arc::new(map);
        }
        if let Ok(mut slot) = self.english_sorted.write() {
            *slot = Arc::new(sorted);
        }
        len
    }

    pub fn english_len(&self) -> usize {
        self.english.read().map(|m| m.len()).unwrap_or(0)
    }

    pub fn load_conversion<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let conv = Converter::from_tsv_path(path)?;
        let len = conv.len();
        if let Ok(mut slot) = self.converter.write() {
            *slot = Arc::new(conv);
        }
        Ok(len)
    }

    /// 直接装载一张映射表（测试或程序内生成时用）。
    pub fn install_converter(&self, conv: Converter) {
        if let Ok(mut slot) = self.converter.write() {
            *slot = Arc::new(conv);
        }
    }

    pub fn conversion_len(&self) -> usize {
        self.converter.read().map(|c| c.len()).unwrap_or(0)
    }

    /// 把候选转成繁体，并保序合并转换后重复的候选（不按 score 重排，避免冲掉自定义词与单声母置顶）。
    fn apply_traditional(&self, candidates: &mut Vec<Candidate>) {
        let conv = match self.converter.read() {
            Ok(slot) if !slot.is_empty() => slot.clone(),
            _ => return,
        };
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut list: Vec<Candidate> = Vec::with_capacity(candidates.len());
        for mut candidate in std::mem::take(candidates) {
            candidate.text = conv.convert(&candidate.text);
            if seen.insert(candidate.text.clone()) {
                list.push(candidate);
            }
        }
        list.truncate(self.config().max_candidates.max(1));
        *candidates = list;
    }

    /// 载入五笔码表（`wubi86.tsv`），替换上一次载入的，返回条数。
    pub fn load_wubi<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let table = wubi::WubiTable::load_tsv(path)?;
        let len = table.len();
        self.set_wubi(Some(Arc::new(table)));
        Ok(len)
    }

    /// 换五笔码表，None 卸掉。
    pub fn set_wubi(&self, table: Option<Arc<wubi::WubiTable>>) {
        if let Ok(mut slot) = self.wubi.write() {
            *slot = table;
        }
    }

    /// 载入了的五笔码表。
    pub fn wubi(&self) -> Option<Arc<wubi::WubiTable>> {
        self.wubi.read().ok().and_then(|t| t.clone())
    }

    pub fn set_max_candidates(&self, max_candidates: usize) {
        self.update_config(|c| c.max_candidates = max_candidates.max(1));
    }

    pub fn set_nnlm_rerank(&self, limit: usize) {
        self.update_config(|c| c.nnlm_rerank = limit);
    }

    pub fn set_associate_beam_depth(&self, depth: usize) {
        self.update_config(|c| c.associate_beam_depth = depth.clamp(1, 4));
    }

    pub fn lexicon(&self) -> &Arc<UserLexicon> {
        &self.lexicon
    }

    pub fn base_lexicon(&self) -> &Arc<dyn Lexicon> {
        &self.base_lexicon
    }

    /// 添加用户词（拼音可以是 ni hao / nihao / xi'an）。
    pub fn add_user_word(&self, pinyin: &str, word: &str, freq: f64) -> Result<()> {
        self.unforget(word);
        self.lexicon.add(pinyin, word, freq)
    }

    /// 特意加进来的词（设置里加、导入）不再算忘掉的。忘掉以后又选了的不用这个：热度的时间比忘掉的晚，
    /// 合并、存盘时按时间就知道又要了（选了又退格撤销的话热度退回去，还算忘掉的）。
    fn unforget(&self, word: &str) {
        let known = self.forgotten.read().is_ok_and(|f| f.contains_key(word));
        if known {
            if let Ok(mut forgotten) = self.forgotten.write() {
                forgotten.remove(word);
            }
        }
    }

    /// 按忘掉的词去掉用户词库里的（合并别的进程存的用户词库、输入习惯以后）。忘掉以后又选过的
    /// （热度的时间更晚）留着；自定义词不动。
    fn drop_forgotten_user_words(&self) {
        let forgotten_copy = match self.forgotten.read() {
            Ok(f) if !f.is_empty() => f.clone(),
            _ => return,
        };
        let words: Vec<String> = match self.history.read() {
            Ok(history) => forgotten_copy
                .iter()
                .filter(|(w, at)| history.get(w.as_str()).map_or(true, |e| e.last_used_ms <= **at))
                .map(|(w, _)| w.clone())
                .collect(),
            Err(_) => return,
        };
        for word in words {
            if !self.lexicon.is_custom(&word) {
                self.lexicon.remove(&word);
            }
        }
    }

    /// 是不是记着忘掉了（测试、诊断用）。
    pub fn is_forgotten(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        self.forgotten.read().is_ok_and(|f| f.contains_key(&word))
    }

    /// 删除用户词，返回是否删掉了。
    pub fn remove_user_word(&self, word: &str) -> bool {
        self.lexicon.remove(word)
    }

    /// 忘掉学过的一个词（候选框里 Ctrl+Delete）：用户词库里的这个词、它的选词热度、
    /// 和它有关的搭配都去掉。词库里本来就有的词删不掉，去掉学到的加分后回到原来的位置。
    /// 设置里加的自定义词不动。返回是否真的忘掉了什么。
    pub fn forget_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        let word = word.as_str();
        if word.is_empty() || self.lexicon.is_custom(word) {
            return false;
        }
        let mut forgot = self.lexicon.remove(word);
        if let Ok(mut history) = self.history.write() {
            forgot |= history.remove(word).is_some();
            // 单字按读音记的（和|he、和|）也去掉
            history.retain(|key, _| key == word || learn::base_word(key) != word);
        }
        if let Ok(mut new_words) = self.new_words.write() {
            forgot |= new_words.remove(word).is_some();
        }
        if let Some(key) = learn::english_word_key(word) {
            if let Ok(mut english) = self.user_english.write() {
                forgot |= english.remove(&key).is_some();
            }
        }
        if let Ok(mut pairs) = self.pairs.write() {
            forgot |= pairs.remove_word(word) > 0;
        }
        if let Ok(mut kp) = self.key_picks.write() {
            forgot |= kp.remove_word(word) > 0;
        }
        if let Ok(mut rb) = self.rollbacks.write() {
            forgot |= rb.remove(word).is_some();
        }
        if let Ok(mut corr) = self.corrections.write() {
            forgot |= corr.remove_word(word) > 0;
        }
        // 同步清理内存级瞬态缓存，防止 30~90 秒内旧态重新回写被遗忘的词
        if let Ok(mut pending) = self.pending_correction.write() {
            if pending.as_ref().is_some_and(|(_, w, _)| w == word) {
                *pending = None;
            }
        }
        if let Ok(mut demoted) = self.recent_demoted.write() {
            demoted.retain(|_, (w, _)| w != word);
        }
        if let Ok(mut snap) = self.last_query_snapshot.write() {
            if let Some((_, cands, _)) = snap.as_mut() {
                cands.retain(|c| c != word);
            }
        }
        if let Ok(mut topics) = self.session_topics.write() {
            topics.retain(|t| t != word);
        }
        // 记下忘掉的时间（这个进程里本来没学过也记：别的应用进程可能学过，合并时按它去掉），跟输入习惯一起存
        if let Ok(mut forgotten) = self.forgotten.write() {
            forgotten.insert(word.to_string(), now_ms());
        }
        // 下一次上屏别再拿刚忘掉的词接搭配
        if let Ok(mut last) = self.last_word.write() {
            if *last == word {
                last.clear();
            }
        }
        forgot
    }

    /// [`Engine::forget_word`] 会不会忘掉什么：word 学过（在用户词库里、有选词热度、是攒着的新词、
    /// 有它在前的搭配、是从候选框里选过的英文原串），又不是设置里加的自定义词。只看不改，候选框的右键菜单据此决定给不给「忘掉这个词」，
    /// 展开面板一屏 36 个都要问，所以每样只查一次表：它在后的搭配要扫一遍全部搭配，不看（选过它才有这种搭配，
    /// 那时也记了选词热度）。
    pub fn can_forget(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        let word = word.as_str();
        if word.is_empty() || self.lexicon.is_custom(word) {
            return false;
        }
        self.lexicon.contains(word)
            || self.history.read().is_ok_and(|h| h.contains_key(word))
            || self.new_words.read().is_ok_and(|n| n.contains_key(word))
            || self.pairs.read().is_ok_and(|p| p.has_prev(word))
            || self.key_picks.read().is_ok_and(|k| k.has_word(word))
            || self.corrections.read().is_ok_and(|c| c.has_wrong(word))
            || learn::english_word_key(word)
                .is_some_and(|key| self.user_english.read().is_ok_and(|e| e.contains_key(&key)))
    }

    pub fn user_words(&self) -> Vec<(String, String, f64)> {
        self.lexicon.words()
    }

    /// 存用户词库（在调用的线程上写完才返回）；按键的线程上用 [`Engine::save_user_dict_async`]。
    pub fn save_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        self.saver.flush();
        self.lexicon.save_tsv(path)
    }

    /// 读用户词库，和内存里的合并（同一个词留大的频次）。记着忘掉了的词不合并回来（见 [`Engine::forget_word`]）。
    pub fn load_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let n = self.lexicon.load_tsv(path)?;
        self.drop_forgotten_user_words();
        Ok(n)
    }

    /// 读自定义词文件（custom.tsv），整体替换上一次读到的；文件不存在就清空。
    pub fn load_custom_words<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        self.lexicon.load_custom(path)
    }

    /// 载入只读分类词库 / 热词表（单文件，整体替换）；文件不存在则清空；不写回用户词库。
    pub fn load_extra_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        self.lexicon.load_extra_paths(&[path])
    }

    /// 载入多个只读分类词库 / 热词表（整体替换）；空列表则清空；不写回用户词库。
    pub fn load_extra_dicts<P: AsRef<std::path::Path>>(&self, paths: &[P]) -> Result<usize> {
        self.lexicon.load_extra_paths(paths)
    }

    pub fn lm(&self) -> Arc<dyn LanguageModel> {
        self.lm
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn config(&self) -> EngineConfig {
        self.config
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// 基于上一词的候选预测（「预测词库」）：先是用户学到的搭配（prev 后面选过的，热的在前，
    /// 热度不到 [`learn::MIN_PICK_HEAT`] 的不算），再是词级语言模型里常跟在 prev 后面的词。
    ///
    /// 返回 (词, 分数)，按分数降序：模型的是对数概率（不大于 0），学到的搭配是 ln(1+热度)（大于 0，排在前面）。
    /// 都是词库里的写法。语言模型没接入预测能力、也没学过时返回空。
    pub fn predict_next(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = self
            .pairs
            .read()
            .map(|pairs| pairs.next_words(prev, now_ms()))
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
            .map(|(word, heat)| (word, heat.ln_1p()))
            .take(limit)
            .collect();
        let lm = self.lm();
        for (word, score) in lm.top_next(prev, limit) {
            if out.len() >= limit {
                break;
            }
            if !out.iter().any(|(w, _)| *w == word) {
                out.push((word, score));
            }
        }
        out
    }

    /// 上屏以后的联想（会话用）：before 是光标前已上屏的字（末尾是刚上屏的 just），返回最多 limit 个
    /// 常跟在后面的词（词库里的写法）。
    pub fn associate(&self, before: &str, just: &str, limit: usize) -> Vec<String> {
        self.associate_with_right(before, just, "", limit)
    }

    /// 判断束搜索生成的 2..=5 字短语是否构成完整自然的词/短语，过滤半截词、叠字虚词与悬空尾字。
    fn is_valid_beam_phrase(&self, text: &str) -> bool {
        let lm = self.lm();
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        if n == 0 {
            return false;
        }
        if n == 1 {
            return true;
        }
        let last = chars[n - 1];
        if chars[n - 1] == chars[n - 2]
            && matches!(last, '了' | '的' | '吗' | '呢' | '吧' | '啊' | '呀')
        {
            return false;
        }
        if n >= 3 && is_dangling_phrase_tail(last, n) {
            return false;
        }
        if lm.knows_word(text).unwrap_or(false) {
            return true;
        }
        if is_dangling_phrase_tail(last, n) {
            return false;
        }
        for split in 1..n {
            let left: String = chars[..split].iter().collect();
            let right: String = chars[split..].iter().collect();
            if lm.knows_word(&left).unwrap_or(false) && lm.knows_word(&right).unwrap_or(false) {
                return true;
            }
        }
        if n == 4 {
            for i in 1..n - 1 {
                for j in i + 1..n {
                    let a: String = chars[..i].iter().collect();
                    let b: String = chars[i..j].iter().collect();
                    let c: String = chars[j..].iter().collect();
                    if lm.knows_word(&a).unwrap_or(false)
                        && lm.knows_word(&b).unwrap_or(false)
                        && lm.knows_word(&c).unwrap_or(false)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 结合光标前文（before）与光标后文（right）的下一词联想：
    /// - 自动过滤已出现在右文开头/接缝处的重复词，以及标点后复读前句的候选；
    /// - 有 NNLM 时，融合用户搭配 + 多尾键多样化 `words.lm` 召回 + 批量 NNLM 多字束生成，
    ///   再由 NNLM 结合完整左右文统一打分并做首字/前缀多样性筛选；
    /// - 无 NNLM 时回退到用户搭配与多尾键词级 LM。
    pub fn associate_with_right(
        &self,
        before: &str,
        just: &str,
        right: &str,
        limit: usize,
    ) -> Vec<String> {
        if limit == 0 || before.trim().is_empty() {
            return Vec::new();
        }
        let lm = self.lm();
        let cfg = self.config();
        let trimmed_before = before.trim_end();
        let right_head: String = right
            .split(['\n', '\r'])
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(12)
            .collect();
        let right_head_chars = right_head.chars().count();
        let right_first_char = right_head.chars().next();
        let not_dup_right = |word: &str| -> bool {
            if right_head.is_empty() {
                return true;
            }
            if right_head.starts_with(word) {
                return false;
            }
            let word_chars = word.chars().count();
            if right_head_chars >= 2 && word.starts_with(&right_head) {
                return false;
            }
            if right_head_chars >= 2
                && word_chars >= 2
                && right_first_char.is_some_and(|rc| word.ends_with(rc))
            {
                return false;
            }
            true
        };

        let just_plain = self.lexicon_form(just);
        let ends_with_punct = trimmed_before.chars().last().is_some_and(is_assoc_punct);
        let before_no_punct =
            trimmed_before.trim_end_matches(|c: char| is_assoc_punct(c) || c.is_whitespace());
        let last_clause = before_no_punct
            .rsplit(|c: char| is_assoc_punct(c) || c == '\n' || c == '\r')
            .next()
            .unwrap_or("")
            .trim();
        let not_echo_before = |word: &str| -> bool {
            if word.is_empty() || word == just || word == just_plain {
                return false;
            }
            let wc = word.chars().count();
            if wc >= 2 && before_no_punct.ends_with(word) {
                return false;
            }
            if !last_clause.is_empty() {
                if wc >= 3 && last_clause.contains(word) {
                    return false;
                }
                if ends_with_punct && wc >= 2 && (last_clause == word || last_clause.starts_with(word)) {
                    return false;
                }
            }
            true
        };

        let mut keys: Vec<String> = Vec::new();
        if let Ok(last) = self.last_word.read() {
            if !last.is_empty() && before.ends_with(&self.shown_text(&last)) {
                keys.push(last.clone());
            }
        }
        let chars: Vec<char> = trimmed_before.chars().collect();
        for n in (1..=chars.len().min(4)).rev() {
            let tail: String = chars[chars.len() - n..].iter().collect();
            if !keys.contains(&tail) {
                keys.push(tail);
            }
        }
        // 为每个尾键提取紧邻的前置词 prev2（优先匹配词级模型已知词，用于三元 LM 预测与打分）
        let find_prev2 = |key: &str| -> Option<String> {
            let klen = key.chars().count();
            if chars.len() <= klen {
                return None;
            }
            let prefix_end = chars.len() - klen;
            for n in (1..=prefix_end.min(4)).rev() {
                let cand: String = chars[prefix_end - n..prefix_end].iter().collect();
                if lm.knows_word(&cand).unwrap_or(false) {
                    return Some(cand);
                }
            }
            None
        };
        let key_prev2: Vec<(String, Option<String>)> = keys
            .iter()
            .map(|k| (k.clone(), find_prev2(k)))
            .collect();

        // 收集所有匹配尾键上的用户高频搭配及其最大衰减热度
        let mut learned: Vec<String> = Vec::new();
        let mut learned_heat: HashMap<String, f64> = HashMap::new();
        if let Ok(pairs) = self.pairs.read() {
            let now = now_ms();
            for key in &keys {
                for (w, heat) in pairs.next_words(key, now) {
                    if heat >= learn::MIN_PICK_HEAT
                        && associable(&w)
                        && not_dup_right(&w)
                        && not_echo_before(&w)
                    {
                        let entry = learned_heat.entry(w.clone()).or_insert(0.0);
                        if heat > *entry {
                            *entry = heat;
                        }
                        if !learned.contains(&w) {
                            learned.push(w);
                        }
                    }
                }
            }
        }

        let nnlm = self.nnlm.read().ok().and_then(|m| m.clone());
        if let Some(model) = &nnlm {
            let context = model.context_tokens(trimmed_before);
            let right_tokens = model.right_context_tokens(&right_head, MAX_RIGHT_SCORE_CHARS);

            let mut pool: std::collections::HashSet<String> = std::collections::HashSet::new();
            for w in &learned {
                pool.insert(w.clone());
            }

            // 1. 种子与多尾键词级 LM 召回（标点后合并种子词与词级句首衔接词，避免只剩套话）
            if ends_with_punct {
                for s in POST_PUNCT_SEEDS {
                    if not_dup_right(s) && not_echo_before(s) {
                        pool.insert((*s).to_string());
                    }
                }
                let mut punct_lm: Vec<(String, f64, f64)> = lm
                    .top_next_prob("。", 60)
                    .into_iter()
                    .filter_map(|(w, sc)| {
                        let wn = w.chars().count();
                        if wn == 0 || wn > 4 || !associable(&w) || !not_dup_right(&w) || !not_echo_before(&w) {
                            return None;
                        }
                        let first = w.chars().next()?;
                        let lp = f64::from(model.next_char_logprob(&context, first));
                        if lp < ASSOCIATE_MIN_LOGPROB {
                            return None;
                        }
                        Some((w, lp, sc))
                    })
                    .collect();
                punct_lm.sort_by(|a, b| {
                    b.1.total_cmp(&a.1)
                        .then_with(|| b.2.total_cmp(&a.2))
                        .then_with(|| a.0.cmp(&b.0))
                });
                for (w, _, _) in punct_lm.into_iter().take(12) {
                    pool.insert(w);
                }
            } else {
                let mut raw_lm: Vec<(String, f64)> = Vec::new();
                let mut seen_lm: std::collections::HashSet<String> =
                    std::collections::HashSet::new();
                // 优先召回 WTLM v2 显式三元搭配（不回退二元，避免 v1 或未命中把 1 字噪声提前灌满）+ 高频口语短语续写尾词
                for (key, prev2) in &key_prev2 {
                    if let Some(p2) = prev2 {
                        for (w, sc) in lm.top_next_trigram_only(p2, key, 24) {
                            let wn = w.chars().count();
                            if wn == 0 || wn > 4 || !associable(&w) || w == *key {
                                continue;
                            }
                            if !not_dup_right(&w) || !not_echo_before(&w) {
                                continue;
                            }
                            if seen_lm.insert(w.clone()) {
                                raw_lm.push((w, sc + 1.2));
                            }
                        }
                    }
                    for cont in crate::jianpin_dict::JianpinPriority::global().continuations(key) {
                        if !associable(cont) || !not_dup_right(cont) || !not_echo_before(cont) {
                            continue;
                        }
                        if let Some(first) = cont.chars().next() {
                            if f64::from(model.next_char_logprob(&context, first))
                                >= ASSOCIATE_MIN_LOGPROB
                            {
                                pool.insert(cont.clone());
                            }
                        }
                    }
                }
                for key in &keys {
                    let key_len = key.chars().count();
                    let hits = lm.top_next_prob(key, ASSOCIATE_LM_PER_KEY);
                    if hits.is_empty() {
                        continue;
                    }
                    let len_bonus = match key_len {
                        4.. => 1.5,
                        3 => 1.0,
                        2 => 0.5,
                        _ => 0.0,
                    };
                    for (w, sc) in hits {
                        let wn = w.chars().count();
                        if wn == 0 || wn > 4 || !associable(&w) || w == *key {
                            continue;
                        }
                        if !not_dup_right(&w) || !not_echo_before(&w) {
                            continue;
                        }
                        if seen_lm.insert(w.clone()) {
                            raw_lm.push((w, sc + len_bonus));
                        }
                    }
                    if key_len >= 2 && raw_lm.len() >= ASSOCIATE_LM_MIN_RAW {
                        break;
                    }
                }
                let mut by_first: Vec<(String, char, f64, f64)> = raw_lm
                    .into_iter()
                    .filter_map(|(w, lm_sc)| {
                        let first = w.chars().next()?;
                        let lp = f64::from(model.next_char_logprob(&context, first));
                        if lp < ASSOCIATE_MIN_LOGPROB {
                            return None;
                        }
                        Some((w, first, lp, lm_sc))
                    })
                    .collect();
                by_first.sort_by(|a, b| {
                    b.2.total_cmp(&a.2)
                        .then_with(|| b.3.total_cmp(&a.3))
                        .then_with(|| a.0.cmp(&b.0))
                });
                let mut per_char: HashMap<char, usize> = HashMap::new();
                let mut picked_lm = 0usize;
                for (w, ch, _, _) in by_first {
                    let cnt = per_char.entry(ch).or_insert(0);
                    if *cnt >= ASSOCIATE_LM_PER_CHAR {
                        continue;
                    }
                    *cnt += 1;
                    pool.insert(w);
                    picked_lm += 1;
                    if picked_lm >= ASSOCIATE_LM_CAP {
                        break;
                    }
                }
            }

            // 2. 批量 NNLM 多字束生成（深度 1..=max_depth，复用 KV 缓存与缓存 Top-K）
            let max_depth = cfg.associate_beam_depth.clamp(1, 4);
            let compact_beam = max_depth <= 2;
            let init_beam_width = if compact_beam { 6 } else { 10 };
            let branch_limit = if compact_beam { 2 } else { 3 };
            let mut beam: Vec<(String, Vec<u32>, f64, char)> = Vec::new();
            for (c, lp) in model.top_next(&context, 24) {
                if is_assoc_beam_char(c) && lp > -5.0 {
                    let mut seq = context.clone();
                    seq.push(model.token(c));
                    beam.push((c.to_string(), seq, f64::from(lp), c));
                    if beam.len() >= init_beam_width {
                        break;
                    }
                }
            }
            for step in 1..=max_depth {
                if beam.is_empty() {
                    break;
                }
                // 最后一步（且至少 2 字）若候选已是词级模型中的已知完整词，直接入池，免去冗余前向计算
                let mut eval_indices: Vec<usize> = Vec::with_capacity(beam.len());
                for (i, (text, _, _, _)) in beam.iter().enumerate() {
                    if step == max_depth && step >= 2 && lm.knows_word(text).unwrap_or(false) {
                        if self.is_valid_beam_phrase(text)
                            && associable(text)
                            && not_dup_right(text)
                            && not_echo_before(text)
                        {
                            pool.insert(text.clone());
                        }
                    } else {
                        eval_indices.push(i);
                    }
                }
                let seq_refs: Vec<&[u32]> = eval_indices
                    .iter()
                    .map(|&i| beam[i].1.as_slice())
                    .collect();
                let tops_batch = model.top_next_many(&seq_refs, 10);
                let mut next_beam: Vec<(String, Vec<u32>, f64, char)> = Vec::new();
                for (&beam_idx, tops) in eval_indices.iter().zip(tops_batch) {
                    let (text, seq, score, root) = &beam[beam_idx];
                    let stop_lp = tops
                        .iter()
                        .filter(|(c, _)| is_assoc_punct(*c) || c.is_whitespace())
                        .map(|(_, lp)| *lp)
                        .fold(f32::NEG_INFINITY, f32::max);
                    let forced_hanzi = tops.iter().find(|(c, _)| is_assoc_beam_char(*c)).copied();
                    let forced_lp = forced_hanzi.map(|(_, lp)| lp).unwrap_or(-99.0);

                    if step == 1 {
                        let is_closing_particle = matches!(
                            text.chars().next(),
                            Some('了' | '吗' | '吧' | '呀' | '啊' | '呢' | '啦')
                        );
                        if (*score >= -2.8 && (stop_lp >= -2.5 || forced_lp < -1.1))
                            || (is_closing_particle && *score >= -2.4)
                        {
                            if associable(text) && not_dup_right(text) && not_echo_before(text) {
                                pool.insert(text.clone());
                            }
                        }
                    } else {
                        let is_forced_incomplete = forced_lp > -0.7;
                        if !is_forced_incomplete
                            && self.is_valid_beam_phrase(text)
                            && associable(text)
                            && not_dup_right(text)
                            && not_echo_before(text)
                        {
                            pool.insert(text.clone());
                            // 移动端 depth=2 时零额外前向开销补 1 步已知 3 字词，避免只出 1~2 字短词
                            if step == max_depth && max_depth == 2 && *score / 2.0 > -1.4 && forced_lp > -1.8 {
                                if let Some((fc, _)) = forced_hanzi {
                                    let mut ext = text.clone();
                                    ext.push(fc);
                                    if lm.knows_word(&ext).unwrap_or(false)
                                        && self.is_valid_beam_phrase(&ext)
                                        && associable(&ext)
                                        && not_dup_right(&ext)
                                        && not_echo_before(&ext)
                                    {
                                        pool.insert(ext);
                                    }
                                }
                            }
                        } else if step == max_depth && is_forced_incomplete {
                            if let Some((fc, _)) = forced_hanzi {
                                let mut ext = text.clone();
                                ext.push(fc);
                                if self.is_valid_beam_phrase(&ext)
                                    && associable(&ext)
                                    && not_dup_right(&ext)
                                    && not_echo_before(&ext)
                                {
                                    pool.insert(ext);
                                }
                            }
                        }
                    }

                    if step < max_depth {
                        let mut added = 0usize;
                        for (c, lp) in tops {
                            if is_assoc_beam_char(c) && lp > -4.2 {
                                let mut ntext = text.clone();
                                ntext.push(c);
                                let mut nseq = seq.clone();
                                nseq.push(model.token(c));
                                next_beam.push((ntext, nseq, *score + f64::from(lp), *root));
                                added += 1;
                                if added >= branch_limit {
                                    break;
                                }
                            }
                        }
                    }
                }
                if step < max_depth {
                    let denom = ((step + 1) as f64).powf(0.8);
                    next_beam.sort_by(|a, b| (b.2 / denom).total_cmp(&(a.2 / denom)));
                    let width = if compact_beam {
                        6
                    } else {
                        match step {
                            1 => 10,
                            2 => 8,
                            _ => 6,
                        }
                    };
                    let mut per_root: HashMap<char, usize> = HashMap::new();
                    let mut pruned = Vec::with_capacity(width);
                    for item in next_beam {
                        let c = per_root.entry(item.3).or_insert(0);
                        if *c >= 2 {
                            continue;
                        }
                        *c += 1;
                        pruned.push(item);
                        if pruned.len() >= width {
                            break;
                        }
                    }
                    beam = pruned;
                }
            }

            // 3. 统一双向上下文打分（融合 NNLM + 词级二元 LM 平衡分 + 同段主题词与会话话题词加权）
            let session_topics: Vec<String> = self
                .session_topics
                .read()
                .map(|q| q.iter().rev().take(16).cloned().collect())
                .unwrap_or_default();
            for topic in session_topics.iter().take(12) {
                if associable(topic) && not_dup_right(topic) && not_echo_before(topic) {
                    pool.insert(topic.clone());
                }
            }
            let earlier_context: String = {
                let before_chars: Vec<char> = before_no_punct.chars().collect();
                if before_chars.len() >= 8 {
                    before_chars[..before_chars.len() - 4].iter().collect()
                } else {
                    String::new()
                }
            };
            let mut cands: Vec<String> = pool
                .into_iter()
                .filter(|w| associable(w) && not_dup_right(w) && not_echo_before(w))
                .collect();
            cands.sort();
            let texts: Vec<&str> = cands.iter().map(String::as_str).collect();
            let split = model.score_many_split_right(&context, &texts, &right_tokens);

            let mut scored: Vec<(String, f64)> = cands
                .into_iter()
                .zip(split)
                .filter_map(|(w, (l, rs))| {
                    let user_heat = learned_heat.get(&w).copied().unwrap_or(0.0);
                    let mine = user_heat >= learn::MIN_PICK_HEAT;
                    let n = w.chars().count().max(1) as f64;
                    let avg_lp = l / n;
                    if !mine && avg_lp < -4.2 {
                        return None;
                    }
                    if mine && avg_lp < -5.8 {
                        return None;
                    }
                    let norm_l = l / n.powf(0.65);
                    // 用户搭配改为连续热度加分而非布尔硬置顶，既优先个人习惯又不让过时误点压死高概率语境
                    let user_bonus = if mine {
                        (0.7 + 0.55 * (1.0 + user_heat).ln()).min(2.2)
                    } else {
                        0.0
                    };
                    let single_penalty = if n == 1.0 && right_tokens.is_empty() {
                        let completes_compound = !ends_with_punct
                            && keys
                                .iter()
                                .filter(|k| (1..=3).contains(&k.chars().count()))
                                .any(|k| {
                                    let joined = format!("{k}{w}");
                                    lm.knows_word(&joined).unwrap_or(false)
                                });
                        if l >= -1.2 || completes_compound {
                            -0.10
                        } else {
                            -0.55
                        }
                    } else {
                        0.0
                    };
                    let lex_bonus = if n >= 2.0 && lm.knows_word(&w).unwrap_or(false) {
                        0.20
                    } else {
                        0.0
                    };
                    let wordlm_bonus = if !ends_with_punct {
                        key_prev2
                            .iter()
                            .filter(|(k, _)| k.chars().count() <= 3)
                            .filter_map(|(k, p2)| {
                                let has_bg = lm.has_bigram(k, &w);
                                let tri_sc = lm.score_trigram(p2.as_deref(), Some(k), &w);
                                if has_bg || (p2.is_some() && tri_sc > 0.0) {
                                    Some(0.18 * tri_sc.clamp(0.0, 4.5))
                                } else {
                                    None
                                }
                            })
                            .fold(0.0f64, f64::max)
                    } else {
                        0.0
                    };
                    let topic_bonus = if n >= 2.0 && avg_lp >= -3.6 {
                        let stem: String = w.chars().take(2).collect();
                        let in_earlier = !earlier_context.is_empty()
                            && (earlier_context.contains(&w)
                                || (stem.chars().count() == 2 && earlier_context.contains(&stem)));
                        let exact_session = session_topics.iter().any(|t| t == &w);
                        let stem_session = !exact_session
                            && stem.chars().count() == 2
                            && session_topics.iter().any(|t| t.starts_with(&stem));
                        if in_earlier {
                            0.35
                        } else if exact_session {
                            0.18
                        } else if stem_session {
                            0.10
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    // 右文得分按右文字数归一化，避免 1 字与 3 字右文权重剧烈漂移
                    let right_bonus = if right_tokens.is_empty() {
                        0.0
                    } else {
                        ASSOCIATE_RIGHT_WEIGHT * (rs / right_tokens.len() as f64)
                    };
                    Some((
                        w,
                        norm_l
                            + user_bonus
                            + single_penalty
                            + lex_bonus
                            + wordlm_bonus
                            + topic_bonus
                            + right_bonus,
                    ))
                })
                .collect();

            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

            // 4. 两轮多样性去重：第一轮限制同首字<=2且不互相前缀包含，不足时第二轮补位
            let mut selected: Vec<String> = Vec::with_capacity(limit);
            let mut per_first: HashMap<char, usize> = HashMap::new();
            let mut leftover: Vec<String> = Vec::new();
            for (w, _) in scored {
                if selected.len() >= limit {
                    break;
                }
                let Some(first) = w.chars().next() else {
                    continue;
                };
                let w_len = w.chars().count();
                let overlaps = selected.iter().any(|s| {
                    let s_len = s.chars().count();
                    if w_len >= 2 && s_len >= 2 {
                        w.starts_with(s.as_str()) || s.starts_with(w.as_str())
                    } else if w_len == 1 && s_len >= 2 {
                        s.starts_with(w.as_str())
                    } else {
                        false
                    }
                });
                let cnt = *per_first.get(&first).unwrap_or(&0);
                if overlaps || cnt >= 2 {
                    leftover.push(w);
                    continue;
                }
                *per_first.entry(first).or_insert(0) += 1;
                selected.push(w);
            }
            for w in leftover {
                if selected.len() >= limit {
                    break;
                }
                if !selected.contains(&w) {
                    selected.push(w);
                }
            }
            return selected;
        }

        // 无 NNLM 回退路径：标点后走高频种子，句中合并多尾键用户搭配与词级 LM
        if ends_with_punct {
            return POST_PUNCT_SEEDS
                .iter()
                .map(|s| (*s).to_string())
                .filter(|w| not_dup_right(w) && not_echo_before(w))
                .take(limit)
                .collect();
        }
        let mut res: Vec<String> = Vec::with_capacity(limit);
        for w in learned {
            if res.len() >= limit {
                break;
            }
            if !res.contains(&w) {
                res.push(w);
            }
        }
        for (key, prev2) in &key_prev2 {
            if res.len() >= limit {
                break;
            }
            if let Some(p2) = prev2 {
                for (word, _) in lm.top_next_trigram_only(p2, key, limit.saturating_mul(2)) {
                    if res.len() >= limit {
                        break;
                    }
                    if associable(&word)
                        && word != *key
                        && not_dup_right(&word)
                        && not_echo_before(&word)
                        && !res.contains(&word)
                    {
                        res.push(word);
                    }
                }
            }
            for (word, _) in self.predict_next(key, limit.saturating_mul(2)) {
                if res.len() >= limit {
                    break;
                }
                if associable(&word)
                    && word != *key
                    && not_dup_right(&word)
                    && not_echo_before(&word)
                    && !res.contains(&word)
                {
                    res.push(word);
                }
            }
        }
        for (key, _) in &key_prev2 {
            if res.len() >= limit {
                break;
            }
            for cont in crate::jianpin_dict::JianpinPriority::global().continuations(key) {
                if res.len() >= limit {
                    break;
                }
                if associable(cont)
                    && not_dup_right(cont)
                    && not_echo_before(cont)
                    && !res.contains(cont)
                {
                    res.push(cont.clone());
                }
            }
        }
        res
    }

    pub fn input(&self, raw: &str) -> Vec<Candidate> {
        self.input_at(raw, now_ms())
    }

    /// 带时间戳的输入：历史特征的时间衰减按 at_ms 计算，便于测试与回放。
    pub fn input_at(&self, raw: &str, at_ms: u64) -> Vec<Candidate> {
        self.try_input_at(raw, at_ms).unwrap_or_default()
    }

    /// 可返回错误的版本，供 CLI/FFI 使用。
    pub fn try_input(&self, raw: &str) -> Result<Vec<Candidate>> {
        self.try_input_at(raw, now_ms())
    }

    /// 九宫格（T9）输入解码，复用全拼的束搜索、双向上下文 NNLM 重排、个人词库与学习历史。
    pub fn try_t9_input(&self, raw: &str) -> Result<Vec<Candidate>> {
        self.try_t9_input_internal(raw, now_ms(), false)
    }

    /// 敏感/密码输入框专用 T9 输入接口：不写查询快照与 `last_words`。
    pub fn try_t9_input_sensitive(&self, raw: &str) -> Result<Vec<Candidate>> {
        let res = self.try_t9_input_internal(raw, now_ms(), true);
        self.clear_query_snapshot();
        res
    }

    pub fn try_t9_input_at(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        self.try_t9_input_internal(raw, at_ms, false)
    }

    fn try_t9_input_internal(
        &self,
        raw: &str,
        at_ms: u64,
        sensitive: bool,
    ) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let display = raw.trim();
        let normalized = display.to_ascii_lowercase();
        let Some(full_graph) = crate::t9::build_t9_graph(&normalized, true, false) else {
            return Ok(Vec::new());
        };
        let fuzzy = cfg.fuzzy;
        let mut merged: Vec<Candidate> = Vec::new();
        if full_graph.has_complete_path() {
            merged.extend(self.query_once(&full_graph, at_ms, fuzzy)?);
        }
        let need_jianpin = crate::t9::digit_count(&normalized) <= 5 || merged.is_empty();
        if need_jianpin {
            if let Some(jp_graph) = crate::t9::build_t9_graph(&normalized, false, true) {
                if jp_graph.has_complete_path() {
                    let mut jp_found = self.query_once(&jp_graph, at_ms, fuzzy)?;
                    jp_found.retain(|c| c.words.iter().all(|w| w.known));
                    merged.extend(jp_found);
                }
            }
        }
        // 九宫格轻量容错兜底：精确路径拼不出多字整词且数字位数 >= 3 时，尝试最多 1 处容错（按反/连击/正交邻键）
        let has_exact_t9_word = merged
            .iter()
            .any(|c| c.words.len() == 1 && c.words[0].known && c.words[0].text.chars().count() >= 2);
        if cfg.typo_correction
            && !has_exact_t9_word
            && crate::t9::digit_count(&normalized) >= 3
        {
            if let Some(typo_graph) = crate::t9::build_t9_typo_graph(&normalized) {
                if typo_graph.has_complete_path() {
                    let mut typo_found = self.query_once_with_max_typos(&typo_graph, at_ms, fuzzy, Some(1))?;
                    typo_found.retain(|c| {
                        c.words.len() == 1
                            && c.words[0].known
                            && c.words[0].text.chars().count() >= 2
                    });
                    merged.extend(typo_found);
                }
            }
        }
        let mut result = dedupe_by_text(merged);
        result.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        result.truncate(cfg.max_candidates.max(1));

        protect_exact_input(&mut result);
        completions_after_exact_words(&mut result);
        typos_after_typed(&mut result);
        fuzzy_after_exact_word(&mut result);
        promote_picked(&mut result);
        self.promote_key_picks(&normalized, at_ms, &mut result);
        self.apply_persistent_corrections(at_ms, &mut result);
        self.apply_backspace_demotions(&normalized, at_ms, &mut result);
        self.promote_custom(&mut result);
        if cfg.traditional {
            self.apply_traditional(&mut result);
        }
        for candidate in &mut result {
            candidate.consumed = raw.len();
        }
        // 句首前缀词候选（例如 64426 中先选「你」消耗 64，剩余 426）
        let leading = raw.len() - raw.trim_start().len();
        if cfg.prefix_candidates > 0 && full_graph.len() >= 2 {
            let fuzzy_view;
            let lexicon: &dyn Lexicon = if fuzzy {
                fuzzy_view = FuzzyLexicon::new(
                    self.lexicon.as_ref(),
                    cfg.fuzzy_groups,
                    cfg.fuzzy_penalty,
                );
                &fuzzy_view
            } else {
                self.lexicon.as_ref()
            };
            let words = crate::beam::first_words(
                &full_graph,
                lexicon,
                &cfg.beam,
                cfg.prefix_candidates,
            );
            let prefix: Vec<Candidate> = words
                .into_iter()
                .map(|(word, cost)| Candidate {
                    text: self.shown_text(&word.text),
                    pinyin: word.pinyin.clone(),
                    score: -cost,
                    features: Feature::default(),
                    consumed: leading + crate::t9::t9_chars_to_bytes(display, word.end),
                    words: vec![CandidateWord {
                        text: word.text,
                        pinyin: word.pinyin,
                        freq: word.freq,
                        known: true,
                    }],
                })
                .collect();
            compose_candidates(&mut result, prefix, cfg.max_candidates.max(1));
        }
        // 翻页长尾：补齐首音节常用单字，便于逐字选词
        if cfg.more_candidates && result.len() < cfg.max_candidates.max(1) {
            let fuzzy_view;
            let lexicon: &dyn Lexicon = if fuzzy {
                fuzzy_view = FuzzyLexicon::new(
                    self.lexicon.as_ref(),
                    cfg.fuzzy_groups,
                    cfg.fuzzy_penalty,
                );
                &fuzzy_view
            } else {
                self.lexicon.as_ref()
            };
            let more = crate::beam::all_first_words(
                &full_graph,
                lexicon,
                &cfg.beam,
                cfg.max_candidates.max(1),
            );
            let max = cfg.max_candidates.max(1);
            for (word, cost) in more {
                if result.len() >= max {
                    break;
                }
                let shown = self.shown_text(&word.text);
                if result.iter().any(|r| r.text == shown) {
                    continue;
                }
                let is_full = word.end >= full_graph.len();
                let consumed = if is_full {
                    raw.len()
                } else {
                    leading + crate::t9::t9_chars_to_bytes(display, word.end)
                };
                result.push(Candidate {
                    text: shown,
                    pinyin: word.pinyin.clone(),
                    score: -cost,
                    features: Feature {
                        coverage_score: if is_full { 1.0 } else { 0.0 },
                        typo_count: word.typos as f32,
                        typo: if word.typos > 0 { 1.0 } else { 0.0 },
                        prefix_completion: (word.completion as f32).min(3.0),
                        full_jianpin: if word.jianpin || word.abbrev > 0 { 1.0 } else { 0.0 },
                        ..Feature::default()
                    },
                    consumed,
                    words: vec![CandidateWord {
                        text: word.text,
                        pinyin: word.pinyin,
                        freq: word.freq,
                        known: true,
                    }],
                });
            }
        }
        // 末级单数字（首键对应字母）单字匹配，确保九键也能逐级递减到单个按键
        if crate::t9::digit_count(&normalized) >= 2 {
            let max = cfg.max_candidates.max(1);
            if let Some(first_digit) = normalized.bytes().find(|b| matches!(b, b'2'..=b'9')) {
                let letters = crate::t9::digit_letters(first_digit);
                let mut single_entries: Vec<LexEntry> = Vec::new();
                for &ch in letters {
                    single_entries.extend(
                        self.lexicon
                            .lookup_common(&[SyllableQuery::Jianpin { letter: ch }]),
                    );
                }
                single_entries.sort_by(|a, b| {
                    b.freq
                        .total_cmp(&a.freq)
                        .then_with(|| a.word.cmp(&b.word))
                });
                let consumed_one = leading + crate::t9::t9_chars_to_bytes(display, 1);
                let mut added = 0usize;
                for entry in single_entries {
                    if result.len() >= max || added >= 30 {
                        break;
                    }
                    if entry.word.chars().count() != 1
                        || (!cfg.beam.rare_ext_chars && entry.is_ext_char())
                    {
                        continue;
                    }
                    let shown = self.shown_text(&entry.word);
                    if result.iter().any(|r| r.text == shown) {
                        continue;
                    }
                    let py = entry
                        .keys
                        .iter()
                        .filter_map(|k| crate::syllable::Syllable::from_id(k.id).map(|s| s.text))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let cost = crate::lexicon::freq_cost(entry.freq, self.lexicon.total_freq());
                    result.push(Candidate {
                        text: shown,
                        pinyin: py.clone(),
                        score: -cost,
                        features: Feature {
                            full_jianpin: 1.0,
                            ..Feature::default()
                        },
                        consumed: consumed_one,
                        words: vec![CandidateWord {
                            text: entry.word,
                            pinyin: py,
                            freq: entry.freq,
                            known: true,
                        }],
                    });
                    added += 1;
                }
            }
        }
        sort_candidates_by_length_desc(&mut result, raw.len(), cfg.max_candidates.max(1));
        settle_corrections(&mut result, raw.len());
        if !sensitive {
            self.record_query_snapshot(raw, &result, at_ms);
            if let Ok(mut last) = self.last_words.write() {
                last.clear();
                for c in &result {
                    if !is_raw_candidate(c) {
                        let words: Vec<String> = c.words.iter().map(|w| w.text.clone()).collect();
                        if cfg.traditional {
                            last.insert(words.concat(), words.clone());
                        }
                        last.insert(c.text.clone(), words);
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn try_input_at(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        self.try_input_internal(raw, at_ms, true)
    }

    /// 敏感/密码输入框专用输入接口：绝不触发可选云端重排，也不保留查询快照与 `last_words`。
    pub fn try_input_sensitive(&self, raw: &str) -> Result<Vec<Candidate>> {
        let res = self.try_input_internal(raw, now_ms(), false);
        self.clear_query_snapshot();
        res
    }

    fn try_input_internal(
        &self,
        raw: &str,
        at_ms: u64,
        allow_cloud: bool,
    ) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let mut result = if cfg.shuangpin {
            self.shuangpin_candidates(raw, at_ms)?
        } else {
            self.pinyin_candidates(raw, None, None, None, at_ms, allow_cloud)?
        };
        self.prepend_custom_codes(raw, &mut result);
        if allow_cloud {
            self.record_query_snapshot(raw, &result, at_ms);
            if let Ok(mut last) = self.last_words.write() {
                last.clear();
                for c in &result {
                    if !is_raw_candidate(c) {
                        let words: Vec<String> = c.words.iter().map(|w| w.text.clone()).collect();
                        if cfg.traditional {
                            last.insert(words.concat(), words.clone());
                        }
                        last.insert(c.text.clone(), words);
                    }
                }
            }
        }
        // 自定义词里的 \n、\t 到这里才换成真的换行、制表符（词库是一行一条的 TSV）
        for c in &mut result {
            if c.text.contains('\\') {
                c.text = unescape_custom(&c.text);
            }
        }
        Ok(result)
    }

    /// 输入正好是某个自定义编码（mail、wdyx）时，把对应的词放在最前面。
    fn prepend_custom_codes(&self, raw: &str, result: &mut Vec<Candidate>) {
        let words = self.lexicon.custom_code_words(raw.trim());
        if words.is_empty() {
            return;
        }
        result.retain(|c| !words.contains(&c.text));
        let front = words.into_iter().map(|text| Candidate {
            pinyin: String::new(),
            score: 0.0,
            features: Feature::default(),
            words: vec![CandidateWord {
                text: text.clone(),
                pinyin: String::new(),
                freq: crate::lexicon::CUSTOM_WORD_FREQ,
                known: true,
            }],
            consumed: raw.len(),
            text,
        });
        result.splice(0..0, front);
    }

    /// 双拼：按键对确定音节，用这些音节查词并和全拼共用排序流程，
    /// 最后把候选用掉的全拼字节数换回双拼键的字节数。
    fn shuangpin_candidates(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let display = raw.trim();
        let leading = raw.len() - raw.trim_start().len();
        let scheme = cfg.shuangpin_scheme;
        let variants = if cfg.fuzzy {
            crate::shuangpin::decode_fuzzy(scheme, display, cfg.fuzzy_groups)
        } else {
            crate::shuangpin::decode(scheme, display)
        };
        let abbrev = self.shuangpin_abbrev_reading(display);
        let Some(first) = variants.first() else {
            if let Some(abbrev) = &abbrev {
                // 按双拼读不通、每个键都是声母（sm）：当全拼的简拼 s'm 打，和全拼打 sm 一样
                let mut result =
                    self.pinyin_candidates(&abbrev.pinyin, Some(display), None, None, at_ms, false)?;
                map_shuangpin_consumed(&mut result, abbrev, raw, display.len(), leading);
                return Ok(result);
            }
            // 翻不了（不是双拼）：只给原始串与英文前缀补全
            let mut result = Vec::new();
            self.append_raw_candidate(display, at_ms, &mut result);
            self.append_english_completions(display, at_ms, &mut result);
            for c in &mut result {
                c.consumed = raw.len();
            }
            return Ok(result);
        };
        // 双拼里每个音节固定两键：配成对的音节已经打全，不能再当前缀补成别的音节
        // （lo'ji 的 ji 不是 jiu 的前缀）；只有奇数键末尾悬空的声母才需要补全（vsg -> zhong'g）。
        let pairs = display
            .bytes()
            .filter(|&b| scheme.is_key(b.to_ascii_lowercase()))
            .count()
            / 2;
        // 有重码（lo / luo）时，各读法的束搜索结果在这里按分数合并，再一起走全拼后面那套按位置排的
        // 步骤（选过的提前、原始串和英文的位置、整句和句首词的穿插、翻页长尾）。不能等排完再按分数
        // 重排或尾追加：重排会把这些位置全打乱，尾追加会让前一组的长尾把候选数填满（#226：loji 里
        // lo 读法硬凑的「咯 | 就」排在 luo 读法打全的「逻辑」前面）。
        let (primary, found) = if variants.len() == 1 {
            (first, None)
        } else {
            let max = cfg.max_candidates.max(1);
            let mut best: Option<(usize, f64)> = None;
            let mut merged = Vec::new();
            for (i, v) in variants.iter().enumerate() {
                let graph = SyllableGraph::from_shuangpin(&v.pinyin, pairs);
                let found = self.query_shuangpin(&graph, at_ms)?;
                let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
                if best.is_none_or(|(_, s)| top > s) {
                    best = Some((i, top));
                }
                merged.extend(found);
            }
            let mut merged = dedupe_by_text(merged);
            merged.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
            merged.truncate(max);
            // 第一名所在的读法当主读法：句首词、翻页长尾和用掉的键数都按它算
            (&variants[best.map_or(0, |b| b.0)], Some(merged))
        };
        let graph = SyllableGraph::from_shuangpin(&primary.pinyin, pairs);
        let mut result = self.pinyin_candidates(
            &primary.pinyin,
            Some(display),
            Some(&graph),
            found,
            at_ms,
            false,
        )?;
        map_shuangpin_consumed(&mut result, primary, raw, display.len(), leading);
        if let Some(abbrev) = abbrev.filter(|a| a.ends.len() <= SHUANGPIN_ABBREV_MAX_KEYS) {
            self.add_shuangpin_abbrev_words(&abbrev, raw, display, leading, &mut result, at_ms)?;
        }
        Ok(result)
    }

    /// 双拼读得通、同样的键也能当简拼时（小鹤的 `zg`：zeng 和 z'g），把简拼对得上的词加进双拼的候选。
    ///
    /// 「只能加」（docs/ENGINE-INVARIANTS.md）：双拼读出来的有词时，它的候选一个不少、先后不变，
    /// 简拼的词（只要词库里够常用的整词，不要几个字硬凑的，最多 [`SHUANGPIN_ABBREV_WORDS`] 个）
    /// 插在它的前 [`SHUANGPIN_ABBREV_AFTER`] 个后面；双拼读出来的一个认识的词都没有时，
    /// 简拼的候选整个排在前面，和读不通时一样。
    fn add_shuangpin_abbrev_words(
        &self,
        abbrev: &crate::shuangpin::Decoded,
        raw: &str,
        display: &str,
        leading: usize,
        result: &mut Vec<Candidate>,
        at_ms: u64,
    ) -> Result<()> {
        let cfg = self.config();
        let known = |c: &Candidate| {
            !is_raw_candidate(c) && !c.words.is_empty() && c.words.iter().all(|w| w.known)
        };
        if !result.iter().any(known) {
            let mut front =
                self.pinyin_candidates(&abbrev.pinyin, Some(display), None, None, at_ms, false)?;
            map_shuangpin_consumed(&mut front, abbrev, raw, display.len(), leading);
            front.retain(|c| !result.iter().any(|r| r.text == c.text));
            result.splice(0..0, front);
            result.truncate(cfg.max_candidates.max(1));
            return Ok(());
        }
        let keys = abbrev.ends.len();
        let mut words: Vec<Candidate> = self
            .query_plain(&abbrev.pinyin, false, at_ms)?
            .into_iter()
            .filter(|c| {
                c.words.len() == 1
                    && c.words[0].known
                    && c.features.typo_count == 0.0
                    && c.pinyin.split_whitespace().count() == keys
            })
            .collect();
        if cfg.traditional {
            self.apply_traditional(&mut words);
        }
        words.retain(|c| !result.iter().any(|r| r.text == c.text));
        words.retain(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ);
        // 候选满了也不挤掉双拼读出来的（翻页长尾最后的生僻字）
        let room = cfg.max_candidates.max(1).saturating_sub(result.len());
        words.truncate(SHUANGPIN_ABBREV_WORDS.min(room));
        if words.is_empty() {
            return Ok(());
        }
        for c in &mut words {
            c.consumed = raw.len();
        }
        let at = SHUANGPIN_ABBREV_AFTER.min(result.len());
        result.splice(at..at, words);
        Ok(())
    }

    /// 全拼的完整流程。`raw_display` 给了的话（双拼），原始串候选用它而不是 raw。
    /// `shuangpin_graph` 给了的话，整句、句首词和翻页候选共用双拼的音节边界。
    /// `found` 给了的话（双拼几种读法合并好的束搜索结果）不再查一遍，直接接着排。
    fn pinyin_candidates(
        &self,
        raw: &str,
        raw_display: Option<&str>,
        shuangpin_graph: Option<&SyllableGraph>,
        found: Option<Vec<Candidate>>,
        at_ms: u64,
        allow_cloud: bool,
    ) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let display = raw.trim();
        let normalized = display.to_ascii_lowercase();
        let has_alnum_digits = shuangpin_graph.is_none()
            && !normalized.is_empty()
            && normalized.bytes().all(|b| b.is_ascii_alphanumeric())
            && normalized.bytes().any(|b| b.is_ascii_digit())
            && normalized.bytes().any(|b| b.is_ascii_alphabetic());
        let mut result = match found {
            Some(found) => found,
            None => match shuangpin_graph {
                Some(graph) => self.query_shuangpin(graph, at_ms)?,
                None => match self.query_plain(&normalized, raw_display.is_none(), at_ms) {
                    Ok(v) => v,
                    Err(_) if has_alnum_digits => Vec::new(),
                    Err(e) => return Err(e),
                },
            },
        };

        protect_exact_input(&mut result);
        completions_after_exact_words(&mut result);
        typos_after_typed(&mut result);
        fuzzy_after_exact_word(&mut result);
        if shuangpin_graph.is_none() && !cfg.shuangpin {
            self.apply_jianpin_priority(&normalized, at_ms, &mut result);
        }
        promote_picked(&mut result);
        self.promote_key_picks(raw_display.unwrap_or(&normalized), at_ms, &mut result);
        self.apply_persistent_corrections(at_ms, &mut result);
        pin_single_initial(&normalized, &mut result);
        self.apply_backspace_demotions(raw_display.unwrap_or(&normalized), at_ms, &mut result);
        result.truncate(cfg.max_candidates.max(1));
        self.promote_custom(&mut result);
        if allow_cloud && shuangpin_graph.is_none() && !cfg.shuangpin {
            self.apply_cloud_rerank(&normalized, at_ms, &mut result);
        }
        self.append_raw_candidate(raw_display.unwrap_or(display), at_ms, &mut result);
        let english_only = drop_forced_chinese(&mut result);
        if shuangpin_graph.is_none() && !cfg.shuangpin {
            self.append_english_completions(raw_display.unwrap_or(display), at_ms, &mut result);
            if !english_only {
                self.append_mixed_cn_en_candidates(
                    raw,
                    raw_display.unwrap_or(display),
                    &normalized,
                    at_ms,
                    &mut result,
                );
            }
        }
        if cfg.traditional {
            self.apply_traditional(&mut result);
        }
        for candidate in &mut result {
            candidate.consumed = raw.len();
        }
        if english_only {
            // 打的是英文词（iphone、hello）：硬解出来的中文都去掉了，也不补句首词
            return Ok(result);
        }
        if cfg.prefix_candidates > 0 && !has_alnum_digits {
            let leading = raw.len() - raw.trim_start().len();
            let mut prefix = self.prefix_candidates(&normalized, shuangpin_graph)?;
            if shuangpin_graph.is_none() {
                let _ = prefix_on_syllable_boundaries(&result, &normalized, &mut prefix);
            }
            for candidate in &mut prefix {
                candidate.consumed = leading + letters_to_bytes(display, candidate.consumed);
                if cfg.traditional {
                    if let Ok(conv) = self.converter.read() {
                        if !conv.is_empty() {
                            candidate.text = conv.convert(&candidate.text);
                        }
                    }
                }
            }
            let mut heads = sentence_heads(&result, &normalized);
            heads.retain(|head| {
                shuangpin_graph
                    .is_none_or(|graph| graph.input().forced_boundaries.contains(&head.consumed))
            });
            for head in &mut heads {
                head.text = self.shown_text(&head.text);
                head.consumed = leading + letters_to_bytes(display, head.consumed);
            }
            if !heads.is_empty() {
                heads.extend(prefix);
                prefix = heads;
            }
            compose_candidates(&mut result, prefix, cfg.max_candidates.max(1));
        }
        if cfg.more_candidates {
            self.append_more_candidates(
                raw,
                &normalized,
                shuangpin_graph,
                raw_display.is_none(),
                &mut result,
            )?;
        }
        // 全拼模式下逐级递减拆分拼音前缀，直到最后匹配到单个字母（双拼键对边界不拆）
        if shuangpin_graph.is_none() && !cfg.shuangpin {
            self.append_sub_syllable_and_single_letter_candidates(raw, display, &normalized, &mut result);
        }
        sort_candidates_by_length_desc(&mut result, raw.len(), cfg.max_candidates.max(1));
        // 最后一步：纠错候选的名额和位置。放在所有按位置挪候选的步骤之后，没有谁能再把它冲掉
        settle_corrections(&mut result, raw.len());
        Ok(result)
    }

    /// 句首词候选：从输入开头起、但没有用完整个输入的词。
    ///
    /// candidate.consumed 先存「用掉的字母数」，由调用方换算成字节。
    fn prefix_candidates(
        &self,
        normalized: &str,
        shuangpin_graph: Option<&SyllableGraph>,
    ) -> Result<Vec<Candidate>> {
        let pinyin_graph;
        let graph = if let Some(shuangpin_graph) = shuangpin_graph {
            shuangpin_graph
        } else {
            let Some(graph) = self.pinyin_word_graph(normalized, false, true) else {
                return Ok(Vec::new());
            };
            pinyin_graph = graph;
            &pinyin_graph
        };
        let cfg = self.config();
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if cfg.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                cfg.fuzzy_groups,
                cfg.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let words = crate::beam::first_words(
            graph,
            lexicon,
            &cfg.beam,
            cfg.prefix_candidates,
        );
        Ok(words
            .into_iter()
            .map(|(word, cost)| Candidate {
                text: word.text.clone(),
                pinyin: word.pinyin.clone(),
                score: -cost,
                features: Feature {
                    typo_count: word.typos as f32,
                    typo: if word.typos > 0 { 1.0 } else { 0.0 },
                    ..Feature::default()
                },
                consumed: word.end,
                words: vec![CandidateWord {
                    text: word.text,
                    pinyin: word.pinyin,
                    freq: word.freq,
                    known: true,
                }],
            })
            .collect())
    }

    /// 全拼候选补词用的图。查句首词时只用补全来判断是否需要简拼。
    fn pinyin_word_graph(
        &self,
        normalized: &str,
        completion: bool,
        prefix_only: bool,
    ) -> Option<SyllableGraph> {
        let parsed = parse(normalized).ok()?;
        if parsed.is_empty() || (prefix_only && parsed.len() < 2) {
            return None;
        }
        let cfg = self.config();
        let options = GraphOptions {
            mode: GraphMode::Full,
            allow_erhua: true,
            typo: cfg.typo_correction && !cfg.shuangpin,
            completion,
        };
        let full = SyllableGraph::build(&parsed, options);
        if full.has_exact_path() || !cfg.jianpin_fallback {
            return Some(full);
        }
        let completion_explains = if prefix_only {
            SyllableGraph::build(
                &parsed,
                GraphOptions {
                    typo: false,
                    completion: true,
                    ..options
                },
            )
            .has_path_without_typo()
        } else {
            full.has_path_without_typo()
        };
        Some(abbrev_graph(&parsed, completion_explains).unwrap_or(full))
    }

    /// 翻页用的长尾：前面几页之后，把输入能对上的词全补上，直到 `max_candidates`。
    ///
    /// 顺序：整个输入的同音词（按词频）→ 句首词（长的在前）→ 第一个音节的常用单字 →
    /// 换一种切法才对得上的词（houxuanci 的「后续」）→ 第一个音节的生僻字 →
    /// 换一种切法才对得上的单字。前面已经有的不重复；排第一的结果没纠错时不补纠错出来的词。
    ///
    /// 输入框里显示的切法（ling'lian'jie）是用户看着打的那一种：整句不对时接下来多半是
    /// 按这个切法一个字一个字选，所以它的常用字排在换切法的词（ling li | an jie 的「凌厉」）
    /// 前面，换切法的单字放到最后。
    fn append_more_candidates(
        &self,
        raw: &str,
        normalized: &str,
        shuangpin_graph: Option<&SyllableGraph>,
        completion: bool,
        result: &mut Vec<Candidate>,
    ) -> Result<()> {
        let cfg = self.config();
        let max = cfg.max_candidates.max(1);
        let display = raw.trim();
        let pinyin_graph;
        let graph = if let Some(shuangpin_graph) = shuangpin_graph {
            shuangpin_graph
        } else {
            let Some(graph) = self.pinyin_word_graph(normalized, completion, false) else {
                return Ok(());
            };
            pinyin_graph = graph;
            &pinyin_graph
        };
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if cfg.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                cfg.fuzzy_groups,
                cfg.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let words = crate::beam::all_first_words(graph, lexicon, &cfg.beam, max);
        if words.is_empty() {
            return Ok(());
        }
        let total = graph.len();
        let exact_top = result
            .iter()
            .find(|c| !is_raw_candidate(c))
            .map(|c| c.features.typo_count == 0.0)
            .unwrap_or(false);
        let to_candidate = |word: BeamWord, cost: f64| {
            let is_full = word.end >= total;
            Candidate {
                text: word.text.clone(),
                pinyin: word.pinyin.clone(),
                score: -cost,
                features: Feature {
                    coverage_score: if is_full { 1.0 } else { 0.0 },
                    typo_count: word.typos as f32,
                    typo: if word.typos > 0 { 1.0 } else { 0.0 },
                    prefix_completion: (word.completion as f32).min(3.0),
                    full_jianpin: if word.jianpin || word.abbrev > 0 { 1.0 } else { 0.0 },
                    ..Feature::default()
                },
                consumed: word.end,
                words: vec![CandidateWord {
                    text: word.text,
                    pinyin: word.pinyin,
                    freq: word.freq,
                    known: true,
                }],
            }
        };
        let mut whole = Vec::new();
        let mut homophones = Vec::new();
        let mut heads = Vec::new();
        for (word, cost) in words {
            if exact_top && word.typos > 0 {
                continue;
            }
            if word.end >= total {
                // 打全了、整个输入正好是词库里的一个词（两个音节以上）：同音词
                let exact = word.typos == 0
                    && word.completion == 0
                    && word.abbrev == 0
                    && !word.jianpin
                    && word.syllable_count >= 2;
                if exact && exact_top {
                    homophones.push(to_candidate(word, cost));
                } else {
                    whole.push(to_candidate(word, cost));
                }
            } else if word.completion == 0 {
                heads.push(to_candidate(word, cost));
            }
        }
        // 句首词只留在音节边界上的（不把一个音节拆开）
        let other_splits = if shuangpin_graph.is_some() {
            Vec::new()
        } else {
            let splits = prefix_on_syllable_boundaries(result, normalized, &mut heads);
            if cfg.shuangpin {
                Vec::new()
            } else {
                splits
            }
        };
        let leading = raw.len() - raw.trim_start().len();
        let mut seen: HashMap<String, ()> = result.iter().map(|c| (c.text.clone(), ())).collect();
        let converter = if cfg.traditional {
            self.converter.read().ok()
        } else {
            None
        };
        // 同音词全部排在句首词和单字前面，接在束搜索给出的整词后面。束搜索只留分数最高的
        // 十来条，名额常被纠错、补全出来的高频词占掉（tongde 的「用的、听得、功德」），
        // 词库里打全了就对得上的词（通的、大创、超梦）反而掉到单字后面，只能一个字一个字选。
        // 两个音节的同音词最多三十来个（按使用频率算 90% 的输入不超过 8 个），不会把单字挤得太远。
        // 原始串/英文候选先拿出来，插完再放回原来的位置（英文词排第 6 的还排第 6）
        let mut raws: Vec<(usize, Candidate)> = Vec::new();
        let mut i = 0;
        while i < result.len() {
            if is_raw_candidate(&result[i]) {
                raws.push((i + raws.len(), result.remove(i)));
            } else {
                i += 1;
            }
        }
        let mut at = result
            .iter()
            .rposition(|c| c.consumed >= raw.len() && c.features.typo_count == 0.0)
            .map_or(0, |i| i + 1);
        // 三个音节以上的同音词还要排在读音一样、几个词拼出来的整句前面（qidongqi：启动器 在 启动 | 其
        // 前面），和 protect_exact_input 对束搜索结果做的一样；用户选过的整句不动。
        // 有音节更少、够常用的整词时（jieran 的「截然」），换切法才对得上的长词（己二胺）不往前提
        let fewest = fewest_exact_syllables(result)
            .into_iter()
            .chain(
                homophones
                    .iter()
                    .filter(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                    .map(|c| c.pinyin.split_whitespace().count()),
            )
            .min();
        for mut candidate in homophones {
            let syllables = candidate.pinyin.split_whitespace().count();
            let long = syllables >= EXACT_LONG_SYLLABLES
                && candidate.words[0].freq >= EXACT_LONG_MIN_FREQ
                && fewest.is_none_or(|n| syllables <= n);
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = raw.len();
            let stitched = result[..at].iter().position(|c| {
                long && c.consumed >= raw.len()
                    && c.words.len() >= 2
                    && c.features.history_use_count == 0.0
                    && same_syllables(c, &candidate)
            });
            // 打全了、够常用的整词不排在补全出来的候选后面（和 protect_exact_input 对束搜索结果做的一样）：
            // 束搜索的名额被补全的词占满时（qingkuan：情况、请况、轻狂……），「请款」只能从这里补进来，
            // 以前插在全部补全候选后面
            let before_completion = (candidate.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                .then(|| {
                    result[..at].iter().position(|c| {
                        c.consumed >= raw.len()
                            && c.features.prefix_completion > 0.0
                            && c.features.history_use_count == 0.0
                    })
                })
                .flatten();
            let place = match (stitched, before_completion) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).unwrap_or(at),
            };
            result.insert(place, candidate);
            at += 1;
        }
        for (i, c) in raws {
            let i = i.min(result.len());
            result.insert(i, c);
        }
        // 超出上限时从后面去掉（原始串/英文候选不动）
        while result.len() > max {
            match result.iter().rposition(|c| !is_raw_candidate(c)) {
                Some(i) if result.len() > 1 => {
                    result.remove(i);
                }
                _ => break,
            }
        }
        // 长尾按 TailTier 分层排：层与层之间按层，同一层里保持束搜索给的顺序
        let single = |c: &Candidate| c.text.chars().count() == 1;
        let mut tail: Vec<(TailTier, Candidate)> = whole
            .into_iter()
            .map(|c| (TailTier::Whole, c))
            .collect();
        for c in heads {
            let tier = match (single(&c), is_rare_char(&c)) {
                (false, _) => TailTier::HeadWord,
                (true, false) => TailTier::HeadChar,
                (true, true) => TailTier::RareChar,
            };
            tail.push((tier, c));
        }
        for c in other_splits {
            let tier = if single(&c) {
                TailTier::OtherSplitChar
            } else {
                TailTier::OtherSplitWord
            };
            tail.push((tier, c));
        }
        tail.sort_by_key(|(tier, _)| *tier); // 稳定排序：同一层里的先后不变
        // 同字时留照着打的那条（同 compose_candidates）：haio 里把 o 当成多按的键纠出来的整词「骸」（hai）已经在前面了，
        // 长尾里照着打的句首字「骸」（hai，o 留着接着打）以前被它按字去重掉。排第一的那条不动
        {
            let typed_tail: std::collections::HashSet<&str> = tail
                .iter()
                .filter(|(_, c)| c.features.typo_count == 0.0)
                .map(|(_, c)| c.text.as_str())
                .collect();
            let first = result.iter().position(|c| !is_raw_candidate(c));
            let mut index = 0usize;
            result.retain(|c| {
                let at = index;
                index += 1;
                let replaced = Some(at) != first
                    && c.features.typo_count > 0.0
                    && typed_tail.contains(c.text.as_str());
                if replaced {
                    seen.remove(&c.text);
                }
                !replaced
            });
        }
        for (_, mut candidate) in tail {
            if result.len() >= max {
                break;
            }
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = if candidate.consumed >= total {
                raw.len()
            } else {
                leading + letters_to_bytes(display, candidate.consumed)
            };
            result.push(candidate);
        }
        for i in 1..result.len() {
            if result[i].score >= result[i - 1].score {
                result[i].score = result[i - 1].score - 1e-3;
            }
        }
        Ok(())
    }

    /// 全拼逐级递减拆分：从已有最短前缀音节往下继续拆子音节（如 `jintian` -> `ji`，`dan` -> `da`），
    /// 直到最后匹配到单个首字母（`j` / `d`），保证任何长度输入都能一级一级向下选字。
    fn append_sub_syllable_and_single_letter_candidates(
        &self,
        raw: &str,
        display: &str,
        normalized: &str,
        result: &mut Vec<Candidate>,
    ) {
        let letters: String = normalized
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect();
        if letters.len() < 2 {
            return;
        }
        let cfg = self.config();
        let max = cfg.max_candidates.max(1);
        let leading = raw.len() - raw.trim_start().len();
        let total_freq = self.lexicon.total_freq();
        let mut seen: std::collections::HashSet<String> =
            result.iter().map(|c| c.text.clone()).collect();

        // 计算已存在的最短多字母前缀长度，从它减 1 往下拆子音节到 2 字母
        let min_existing = result
            .iter()
            .filter(|c| !is_raw_candidate(c) && c.consumed < raw.len())
            .filter_map(|c| {
                let slice = raw.get(leading..c.consumed)?;
                let cnt = slice.chars().filter(|ch| ch.is_ascii_alphabetic()).count();
                (cnt >= 2).then_some(cnt)
            })
            .min()
            .unwrap_or_else(|| letters.len().min(6));

        for len in (2..min_existing).rev() {
            if result.len() >= max {
                return;
            }
            let Some(syl) = crate::syllable::Syllable::from_text(&letters[..len]) else {
                continue;
            };
            let mut entries = self
                .lexicon
                .lookup_common(&[SyllableQuery::Full {
                    id: syl.id,
                    erhua: false,
                }]);
            entries.sort_by(|a, b| {
                b.freq
                    .total_cmp(&a.freq)
                    .then_with(|| a.word.cmp(&b.word))
            });
            let consumed = leading + letters_to_bytes(display, len);
            let mut added = 0usize;
            for entry in entries {
                if result.len() >= max || added >= 24 {
                    break;
                }
                if !cfg.beam.rare_ext_chars && entry.is_ext_char() {
                    continue;
                }
                let shown = self.shown_text(&entry.word);
                if !seen.insert(shown.clone()) {
                    continue;
                }
                let py = entry
                    .keys
                    .iter()
                    .filter_map(|k| crate::syllable::Syllable::from_id(k.id).map(|s| s.text))
                    .collect::<Vec<_>>()
                    .join(" ");
                let cost = crate::lexicon::freq_cost(entry.freq, total_freq);
                result.push(Candidate {
                    text: shown,
                    pinyin: py.clone(),
                    score: -cost,
                    features: Feature::default(),
                    consumed,
                    words: vec![CandidateWord {
                        text: entry.word,
                        pinyin: py,
                        freq: entry.freq,
                        known: true,
                    }],
                });
                added += 1;
            }
        }

        // 最后一层：单个首字母匹配（consumed = 1 个字母）
        // 当候选池较大（如移动端 max=120）且前面同音长尾填满列表时，预留至多 12 个尾部保底槽位给单字母退级
        let consumed_one = leading + letters_to_bytes(display, 1);
        let has_single_letter = result
            .iter()
            .any(|c| !is_raw_candidate(c) && c.consumed == consumed_one);
        if result.len() >= max && !has_single_letter && max >= 30 {
            let reserve = 12usize.min(max / 5);
            let mut trimmed = 0usize;
            while trimmed < reserve && result.len() > max - reserve {
                if let Some(pos) = result
                    .iter()
                    .rposition(|c| !is_raw_candidate(c) && c.consumed < raw.len() && c.consumed > consumed_one)
                {
                    let removed = result.remove(pos);
                    seen.remove(&removed.text);
                    trimmed += 1;
                } else {
                    break;
                }
            }
        }
        if result.len() >= max {
            return;
        }
        let first_byte = letters.as_bytes()[0];
        let mut single_entries: Vec<LexEntry> = Vec::new();
        if let Some(syl) = crate::syllable::Syllable::from_text(&letters[..1]) {
            single_entries.extend(self.lexicon.lookup_common(&[SyllableQuery::Full {
                id: syl.id,
                erhua: false,
            }]));
        }
        single_entries.extend(
            self.lexicon
                .lookup_common(&[SyllableQuery::Jianpin { letter: first_byte }]),
        );
        single_entries.sort_by(|a, b| {
            b.freq
                .total_cmp(&a.freq)
                .then_with(|| a.word.cmp(&b.word))
        });
        let mut added = 0usize;
        for entry in single_entries {
            if result.len() >= max || added >= 40 {
                break;
            }
            if entry.word.chars().count() != 1
                || (!cfg.beam.rare_ext_chars && entry.is_ext_char())
            {
                continue;
            }
            let shown = self.shown_text(&entry.word);
            if !seen.insert(shown.clone()) {
                continue;
            }
            let py = entry
                .keys
                .iter()
                .filter_map(|k| crate::syllable::Syllable::from_id(k.id).map(|s| s.text))
                .collect::<Vec<_>>()
                .join(" ");
            let cost = crate::lexicon::freq_cost(entry.freq, total_freq);
            result.push(Candidate {
                text: shown,
                pinyin: py.clone(),
                score: -cost,
                features: Feature {
                    full_jianpin: 1.0,
                    ..Feature::default()
                },
                consumed: consumed_one,
                words: vec![CandidateWord {
                    text: entry.word,
                    pinyin: py,
                    freq: entry.freq,
                    known: true,
                }],
            });
            added += 1;
        }
    }

    /// 全拼下输入能否不靠纠错、补全切成完整音节。
    fn is_plain_pinyin(&self, display: &str) -> bool {
        if self.config().shuangpin {
            return false;
        }
        let Ok(parsed) = parse(&display.to_ascii_lowercase()) else {
            return false;
        };
        SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        )
        .has_complete_path()
    }

    /// 英文/未登录输入：保证原始输入本身可以作为候选上屏。
    ///
    /// 放在第几位：
    /// - 拼音完整、没纠错的中文排前面，原始串垫底（she -> 社 设 ……）；
    /// - 输入是已知英文词，而中文要靠纠错才凑得出来：英文排第一
    ///   （hello、github、python 不该被改成乱码中文）；中文只差最后一个音节没打完
    ///   （bug、diy）时排第二；拼音本身就完整（she、long）时全拼排第四、双拼排第六；
    /// - 不认识的串：中文全是未登录兜底时排第一，中文纠了 2 处以上排第二，其余垫底。
    ///
    /// 原始串一定留在列表里，不会被截断挤掉。
    fn append_raw_candidate(&self, display: &str, at_ms: u64, candidates: &mut Vec<Candidate>) {
        let cfg = self.config();
        if !cfg.english_candidate || display.is_empty() || display.len() > 32 {
            return;
        }
        if !display.bytes().any(|b| b.is_ascii_alphabetic()) {
            return;
        }
        // 用户从候选框里选过收下且未衰减过期的英文原串（Verah）优先于内置词表与科技缩写表
        let key = display.to_ascii_lowercase();
        let user_word = self
            .user_english
            .read()
            .ok()
            .and_then(|m| {
                m.get(&key)
                    .filter(|w| Self::is_learned_english_active(w, at_ms))
                    .map(|w| w.text.clone())
            });
        let learned = user_word.is_some();
        let tech_word = if cfg.shuangpin && key.len() <= 2 {
            None
        } else {
            lookup_tech_english(&key).map(str::to_string)
        };
        // 全小写输入且词表里有标准写法时用标准写法（用户词 > 科技词表 > 内置词表）
        let english = user_word
            .or(tech_word)
            .or_else(|| {
                self.english
                    .read()
                    .ok()
                    .and_then(|m| m.get(&key).cloned())
            });
        let text = match &english {
            Some(word) if display.bytes().all(|b| !b.is_ascii_uppercase()) => word.clone(),
            _ => display.to_string(),
        };
        if candidates
            .iter()
            .any(|c| c.text.eq_ignore_ascii_case(&text))
        {
            return;
        }
        // 输入本身是不是一串完整的拼音（she、me、long），或者已经有不靠纠错和
        // 补全的完整中文候选（双拼下只能看后者）
        // 全拼混简拼（he l l o -> 合理了哦）是硬凑出来的，不算
        let exact = self.is_plain_pinyin(display)
            || candidates.iter().any(|c| {
                c.features.coverage_score >= 1.0
                    && c.features.typo_count == 0.0
                    && c.features.prefix_completion == 0.0
                    && !c.words.iter().any(|w| !w.known)
                    && !is_mixed_jianpin(c)
            });
        // 第一个中文候选在中间就有只打了声母的音节（hello -> he l l o）：
        // 不像是还在打拼音，英文排第一
        let inner_abbrev = candidates
            .first()
            .is_some_and(|c| is_mixed_jianpin(c) && abbrev_before_last(c));
        // 打了大写（Hello、Verah）却只能凑成混简拼（he l l o -> 合理了哦）、靠纠错
        // （Verah -> ve'ra'h -> 个大和）或未登录单字：要的是原样上屏。
        // 有靠纠错才凑出来的词时中文排第二也容易误按空格，所以只要纠了错就算。
        let literal = display.bytes().any(|b| b.is_ascii_uppercase())
            && candidates.first().is_some_and(|c| {
                is_mixed_jianpin(c)
                    || c.features.typo_count > 0.0
                    || !c.words.iter().any(|w| w.known)
            });
        let top_typos = candidates
            .first()
            .map(|c| c.features.typo_count)
            .unwrap_or(0.0);
        let has_known_word = candidates
            .first()
            .map(|c| c.words.iter().any(|w| w.known))
            .unwrap_or(false);
        // 第一名是几个词凑的整句（ok -> 哦 | 可）：不是「一个词还没打完」
        let top_sentence = candidates.first().is_some_and(is_sentence);
        let position = if learned {
            // 用户自己从候选框里选过收下的（Verah）：打 verah 就是要它，
            // 若本身也是完整拼音（long、she），中文前三名在前、英文紧随其后（第一页可见）
            if exact {
                Some(3)
            } else {
                Some(0)
            }
        } else if english.is_some() {
            if exact {
                // 本身就是拼音的已知英文词（fan、long、she、ai、go）：中文前三名在前、英文紧随其后
                if cfg.shuangpin {
                    Some(5)
                } else {
                    Some(3)
                }
            } else if top_typos == 0.0 && has_known_word && !inner_abbrev && !top_sentence {
                // 中文只是最后一个音节没打完（bug -> 不过、diy -> 第一），
                // 用户多半还在打拼音，英文排第二
                Some(1)
            } else {
                Some(0)
            }
        } else if exact {
            // 全拼下长度 >= 3 的纯字母串（如 rime、mini、sudo），即便恰好也是合法拼音，
            // 仍挂在完整中文候选之后供点选并 1 次学会（不打断前排同音单字，双拼不插入）
            if !cfg.shuangpin
                && display.len() >= 3
                && display.bytes().all(|b| b.is_ascii_alphabetic())
            {
                None
            } else {
                return;
            }
        } else if !has_known_word {
            Some(0)
        } else if literal {
            Some(0)
        } else if top_typos >= 2.0 {
            Some(1)
        } else {
            None
        };
        let max = cfg.max_candidates.max(1);
        if position.is_none() && exact && candidates.len() >= max {
            return;
        }
        let at = position.unwrap_or(candidates.len()).min(candidates.len());
        // 分数夹在前后两个候选之间，后面无论怎么重新排序（繁体转换会重排）位置都不变
        let score = match (
            at.checked_sub(1).and_then(|i| candidates.get(i)),
            candidates.get(at),
        ) {
            (None, None) => -1.0,
            (None, Some(next)) => next.score + 1.0,
            (Some(prev), None) => prev.score - 1.0,
            (Some(prev), Some(next)) => (prev.score + next.score) / 2.0,
        };
        let raw = Candidate {
            text,
            pinyin: display.to_ascii_lowercase(),
            score,
            features: Feature::default(),
            words: vec![CandidateWord {
                text: display.to_string(),
                pinyin: String::new(),
                freq: 0.0,
                known: english.is_some(),
            }],
            consumed: display.len(),
        };
        candidates.insert(at, raw);
        if candidates.len() > max {
            // 截掉的是原始串以外的最后一个
            let drop = if at == candidates.len() - 1 {
                candidates.len() - 2
            } else {
                candidates.len() - 1
            };
            candidates.remove(drop);
        }
    }

    /// 英文前缀补全：输入纯英文字母（如 `gith` -> `GitHub`、`pyth` -> `Python`、`echoi` -> `EchoIME`）时，
    /// 从用户英文词表、科技词表与内置 `english.txt` 中按前缀补齐最多 2 个常见英文候选。
    fn append_english_completions(&self, display: &str, at_ms: u64, candidates: &mut Vec<Candidate>) {
        let cfg = self.config();
        if !cfg.english_candidate || display.len() < 2 || display.len() > 24 {
            return;
        }
        if !display.bytes().all(|b| b.is_ascii_alphabetic()) {
            return;
        }
        let max = cfg.max_candidates.max(1);
        // 只有候选里已经出现英文原串且其后仍有空位时才紧随补全，避免向纯中文/双拼候选硬插英文词
        let Some(raw_pos) = candidates.iter().position(is_raw_candidate) else {
            return;
        };
        let mut insert_at = raw_pos + 1;
        if insert_at >= max {
            return;
        }

        let has_upper = display.bytes().any(|b| b.is_ascii_uppercase());
        let plain_pinyin = self.is_plain_pinyin(display);
        let allow_dict_completion = !plain_pinyin || has_upper;
        let allow_user_completion =
            allow_dict_completion || (display.len() >= 4 && raw_pos >= 3);
        if !allow_user_completion {
            return;
        }

        let lower = display.to_ascii_lowercase();
        let mut found: Vec<(String, u8, usize)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = candidates
            .iter()
            .map(|c| c.text.to_ascii_lowercase())
            .collect();

        // 1. 用户已学英文词优先（未衰减过期且长度 >= 2 即可补全）
        if let Ok(user_en) = self.user_english.read() {
            for (k, w) in user_en.iter() {
                if Self::is_learned_english_active(w, at_ms)
                    && k.len() > lower.len()
                    && k.starts_with(&lower)
                {
                    if seen.insert(k.clone()) {
                        found.push((w.text.clone(), 0, k.len()));
                    }
                }
            }
        }
        // 2. 高频科技词表与内置 english.txt（仅对非纯拼音或显式含大写的输入触发，避免污染 ren/lin/can 等拼音）
        if allow_dict_completion && lower.len() >= 3 {
            for &(k, v) in TECH_ENGLISH_WORDS {
                if k.len() > lower.len() && k.starts_with(&lower) && seen.insert(k.to_string()) {
                    found.push((v.to_string(), 1, k.len()));
                }
            }
            // 3. 内置 english.txt 二分前缀扫描（仅取较短常见补全，最多扫 64 条）
            if let Ok(sorted) = self.english_sorted.read() {
                let start = sorted.partition_point(|(k, _)| k.as_str() < lower.as_str());
                let mut scanned = 0usize;
                for (k, v) in &sorted[start..] {
                    if !k.starts_with(&lower) || scanned >= 64 {
                        break;
                    }
                    scanned += 1;
                    if k.len() > lower.len()
                        && k.len() <= lower.len() + 6
                        && seen.insert(k.clone())
                    {
                        found.push((v.clone(), 2, k.len()));
                    }
                }
            }
        }
        if found.is_empty() {
            return;
        }
        found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)).then_with(|| a.0.cmp(&b.0)));
        found.truncate(2);

        for (word, _, _) in found {
            if insert_at >= max || insert_at > candidates.len() {
                break;
            }
            let score = match (
                insert_at.checked_sub(1).and_then(|i| candidates.get(i)),
                candidates.get(insert_at),
            ) {
                (None, None) => -1.0,
                (None, Some(next)) => next.score + 0.5,
                (Some(prev), None) => prev.score - 0.5,
                (Some(prev), Some(next)) => (prev.score + next.score) / 2.0,
            };
            let cand = Candidate {
                text: word.clone(),
                pinyin: word.to_ascii_lowercase(),
                score,
                features: Feature::default(),
                words: vec![CandidateWord {
                    text: word,
                    pinyin: String::new(),
                    freq: 0.0,
                    known: true,
                }],
                consumed: display.len(),
            };
            candidates.insert(insert_at, cand);
            insert_at += 1;
            if candidates.len() > max {
                if let Some(drop_idx) = candidates[insert_at..]
                    .iter()
                    .rposition(|c| !is_raw_candidate(c))
                    .map(|rel| insert_at + rel)
                {
                    candidates.remove(drop_idx);
                } else {
                    candidates.pop();
                }
            }
        }
    }

    /// 严格无纠错、无未登录兜底、无 NNLM 的轻量中文子串快解（供中英混排的中文段使用）。
    fn decode_clean_chinese_top1(&self, zh: &str) -> Option<Candidate> {
        if zh.is_empty() || !zh.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let parsed = parse(zh).ok()?;
        if parsed.is_empty() {
            return None;
        }
        let graph = SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        );
        if !graph.has_exact_path() {
            return None;
        }
        let mut cfg = self.config().beam;
        cfg.beam_size = cfg.beam_size.min(8);
        cfg.histories_per_word = 1;
        let lm = self.lm();
        let paths = beam_search(&graph, self.lexicon.as_ref(), lm.as_ref(), &cfg);
        let best = paths
            .into_iter()
            .filter(|p| {
                p.coverage >= 1.0
                    && p.typos == 0
                    && p.completion == 0
                    && !p.words.is_empty()
                    && p.words.iter().all(|w| w.known && !w.jianpin && w.abbrev == 0)
            })
            .max_by(|a, b| a.score.total_cmp(&b.score).then_with(|| b.text.cmp(&a.text)))?;
        Some(Candidate {
            text: best.text,
            pinyin: best.pinyin,
            score: best.score,
            features: Feature {
                coverage_score: 1.0,
                ..Feature::default()
            },
            words: best
                .words
                .into_iter()
                .map(|w| CandidateWord {
                    text: w.text,
                    pinyin: w.pinyin,
                    freq: w.freq,
                    known: w.known,
                })
                .collect(),
            consumed: zh.len(),
        })
    }

    /// 宽松中文子串快解（允许简拼与轻度单处纠错，仅在严格全拼无解且存在强英文锚点时回退）。
    fn decode_relaxed_chinese_top1(&self, zh: &str) -> Option<Candidate> {
        if zh.is_empty() || zh.len() > 28 || !zh.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        if let Some(clean) = self.decode_clean_chinese_top1(zh) {
            return Some(clean);
        }
        let parsed = parse(zh).ok()?;
        if parsed.is_empty() {
            return None;
        }
        let engine_cfg = self.config();
        let graph = SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Jianpin,
                allow_erhua: true,
                typo: engine_cfg.typo_correction && zh.len() >= 3,
                completion: false,
            },
        );
        let mut cfg = engine_cfg.beam;
        cfg.beam_size = cfg.beam_size.min(8);
        cfg.histories_per_word = 1;
        let lm = self.lm();
        let paths = beam_search(&graph, self.lexicon.as_ref(), lm.as_ref(), &cfg);
        let best = paths
            .into_iter()
            .filter(|p| {
                p.coverage >= 1.0
                    && p.typos <= 1
                    && !p.words.is_empty()
                    && p.words.iter().all(|w| w.known)
            })
            .max_by(|a, b| a.score.total_cmp(&b.score).then_with(|| b.text.cmp(&a.text)))?;
        Some(Candidate {
            text: best.text,
            pinyin: best.pinyin,
            score: best.score - 2.0,
            features: Feature {
                coverage_score: 1.0,
                typo_count: best.typos as f32,
                ..Feature::default()
            },
            words: best
                .words
                .into_iter()
                .map(|w| CandidateWord {
                    text: w.text,
                    pinyin: w.pinyin,
                    freq: w.freq,
                    known: w.known,
                })
                .collect(),
            consumed: zh.len(),
        })
    }

    /// 返回用户已学英文词列表（按热度降序，供语音提示词与热词使用）。
    pub fn top_user_english_words(&self, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let now = now_ms();
        let Ok(guard) = self.user_english.read() else {
            return Vec::new();
        };
        let mut items: Vec<(String, f64)> = guard
            .values()
            .filter(|w| Self::is_learned_english_active(w, now) && !w.text.is_empty())
            .map(|w| (w.text.clone(), learn::decayed(w.entry, now)))
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items.into_iter().take(limit).map(|(w, _)| w).collect()
    }

    /// 查找某个子串是否适合作为中英混排的英文锚点，返回 `(标准写法, 是否强锚点, 是否启发式大写锚点)`。
    /// 支持用户已学英文词、科技词表（含 `k8s`/`gpt4`/`mp4`/`5g` 等含数字词）、显式大写边界词与内置 `english.txt`。
    fn resolve_mixed_english_anchor(
        &self,
        display_slice: &str,
        lower_slice: &str,
        start: usize,
        full_display: &str,
        at_ms: u64,
        user_en: Option<&HashMap<String, learn::EnglishWord>>,
        en_dict: Option<&HashMap<String, String>>,
    ) -> Option<(String, bool, bool)> {
        let len = lower_slice.len();
        if !(2..=24).contains(&len) {
            return None;
        }
        if !lower_slice.bytes().any(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let has_upper = display_slice.bytes().any(|b| b.is_ascii_uppercase());
        let has_digit = lower_slice.bytes().any(|b| b.is_ascii_digit());
        let has_vowel = lower_slice
            .bytes()
            .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u'));
        // 1. 用户已学英文词（须仍在衰减有效期内；全小写 <=3 字母短串不作强锚点）
        if !has_digit {
            if let Some(w) = user_en
                .and_then(|m| m.get(lower_slice))
                .filter(|w| Self::is_learned_english_active(w, at_ms))
            {
                if has_upper || len >= 4 || !self.is_plain_pinyin(lower_slice) {
                    let text = if has_upper {
                        display_slice.to_string()
                    } else {
                        w.text.clone()
                    };
                    let strong = has_upper || len >= 4;
                    return Some((text, strong, false));
                }
            }
        }
        // 2. 高频科技缩写/词表（含 k8s / gpt4 / mp4 / 5g 等含数字缩写，优先采用标准大小写）
        // 为避免劫持中文简拼（wojs/nipy/zhegecd/zhegessh 等）：
        // - 全小写 2 字母纯辅音缩写（js/py/ts/mr/cd/db/rs/pr/vr）与 ci/gui 不自动当混排锚点，需显式大写；
        // - 其余全小写 2 字母缩写（ai/go/ui/ip/id/os/io）及 3 字母纯辅音缩写（ssh/sql/css/xml/pdf 等）
        //   仅作弱锚点（strong=false），绝不强抢中文/混简拼首位。
        if let Some(tech) = lookup_tech_english(lower_slice) {
            if !has_upper && !has_digit {
                if matches!(lower_slice, "ci" | "gui") || (len == 2 && !has_vowel) {
                    return None;
                }
            }
            let strong = has_upper
                || has_digit
                || len >= 4
                || (len == 3 && has_vowel && (lower_slice == "api" || !self.is_plain_pinyin(lower_slice)));
            let text = if has_upper {
                display_slice.to_string()
            } else {
                tech.to_string()
            };
            return Some((text, strong, false));
        }
        // 3. 内置 english.txt（仅限长度 >= 4 且非合法拼音，或用户显式输入了大写；
        //    常用 2~3 字母科技词已收录在 TECH_ENGLISH_WORDS，不再放行普通 3 字母词如 ann/tin/peg/rug/did/dal）
        if !has_digit && (len >= 4 || has_upper) {
            if let Some(word) = en_dict.and_then(|m| m.get(lower_slice)) {
                let non_pinyin = !self.is_plain_pinyin(lower_slice);
                if non_pinyin || has_upper {
                    let text = if has_upper {
                        display_slice.to_string()
                    } else {
                        word.clone()
                    };
                    let strong = has_upper || len >= 5;
                    return Some((text, strong, false));
                }
            }
        }
        // 4. 显式大写锚点（如 `woyongMyAppceshi` 中的 `MyApp`、`kanPRma` 中的 `PR`、`yongDockerbushu` 中的 `Docker`）：
        // 句首仅首字母大写（如误按 Shift 打出的 `Women`/`Zhege`）不走启发式截断，只接受：
        // - 全大写缩写（`PR`/`GPT`/`K8S`）；
        // - 驼峰命名（`MyApp`/`EchoIME`）；
        // - 句中（`start > 0`）显式大写开头的非拼音英文段（如 `yongDockerbushu`）。
        let bytes = display_slice.as_bytes();
        if bytes[0].is_ascii_uppercase() {
            let prev_is_upper = start > 0
                && full_display
                    .as_bytes()
                    .get(start - 1)
                    .is_some_and(|b| b.is_ascii_uppercase());
            // 不把连续大写中间硬截断（例如 `PR` 不拆出 `R`）
            if !prev_is_upper {
                let all_upper_or_digit = bytes
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
                let is_camel = bytes[1..].iter().any(|b| b.is_ascii_uppercase());
                let non_pinyin = has_digit || !self.is_plain_pinyin(lower_slice);
                let next_is_upper = full_display
                    .as_bytes()
                    .get(start + len)
                    .is_some_and(|b| b.is_ascii_uppercase());
                // 全大写缩写至少 2 字母且紧邻后方不是大写（避免把 `HTTP` 截成 `HT`）
                if all_upper_or_digit && !next_is_upper && len <= 12 {
                    return Some((display_slice.to_string(), true, true));
                }
                // 驼峰命名（MyApp / EchoIME）或句中显式大写的非拼音词（yongDockerbushu）
                if !next_is_upper && (is_camel || (start > 0 && len >= 3 && non_pinyin)) {
                    return Some((display_slice.to_string(), true, true));
                }
            }
        }
        None
    }

    /// 末尾英文前缀补全锚点（仅在输入末尾触发，如 `wozaiyonggith` -> `gith` 补全为 `GitHub`）。
    /// 返回 `(补全词, 是否强锚点)`：只有用户已学英文、科技词表或显式大写前缀为强锚点；
    /// 普通全小写 `english.txt` 前缀（如 `mingtiansw` 中的 `answ -> answer`）为弱锚点，不抢正常中文首位。
    fn resolve_mixed_trailing_prefix(
        &self,
        display_slice: &str,
        lower_slice: &str,
        at_ms: u64,
        user_en: Option<&HashMap<String, learn::EnglishWord>>,
        en_sorted: Option<&[(String, String)]>,
    ) -> Option<(String, bool)> {
        let len = lower_slice.len();
        if !(3..=16).contains(&len) || !lower_slice.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let has_upper = display_slice.bytes().any(|b| b.is_ascii_uppercase());
        if !has_upper && (len < 4 || self.is_plain_pinyin(lower_slice)) {
            return None;
        }
        // 1. 用户已学英文词优先
        if let Some(u) = user_en {
            let mut best: Option<(String, f64)> = None;
            for (k, w) in u {
                if Self::is_learned_english_active(w, at_ms)
                    && k.len() > len
                    && k.starts_with(lower_slice)
                {
                    let score = learn::decayed(w.entry, at_ms);
                    if best
                        .as_ref()
                        .is_none_or(|(bw, bs)| score > *bs || (score == *bs && w.text.len() < bw.len()))
                    {
                        best = Some((w.text.clone(), score));
                    }
                }
            }
            if let Some((w, _)) = best {
                return Some((w, true));
            }
        }
        // 2. 科技词表前缀匹配（选最短常见词，如 gith -> GitHub、pyth -> Python）
        let mut best_tech: Option<&'static str> = None;
        for &(k, v) in TECH_ENGLISH_WORDS {
            if k.len() > len && k.starts_with(lower_slice) {
                if best_tech.is_none_or(|cur| v.len() < cur.len()) {
                    best_tech = Some(v);
                }
            }
        }
        if let Some(w) = best_tech {
            return Some((w.to_string(), true));
        }
        // 3. 内置 english.txt 前缀匹配（二分查找，选最短词；无大写时仅作弱锚点）
        if let Some(sorted) = en_sorted {
            let idx = sorted.partition_point(|(k, _)| k.as_str() < lower_slice);
            let mut best_dict: Option<&str> = None;
            for (k, v) in sorted.iter().skip(idx).take(24) {
                if !k.starts_with(lower_slice) {
                    break;
                }
                if k.len() > len && best_dict.is_none_or(|cur| v.len() < cur.len()) {
                    best_dict = Some(v.as_str());
                }
            }
            if let Some(w) = best_dict {
                return Some((w.to_string(), has_upper));
            }
        }
        None
    }

    /// 中英混排候选生成：支持单段与多段中英混排（如 `iphoneshouji` -> `iPhone手机`、
    /// `woyongpython` -> `我用Python`、`zhegeapijiekou` -> `这个API接口`、
    /// `yongdockerbushupython` -> `用Docker部署Python`、`woyongMyAppceshi` -> `我用MyApp测试`、
    /// `yongk8sbushu` -> `用K8s部署`、`woyonggith` -> `我用GitHub`），并在严格全拼无解时
    /// 自动回退至宽松中文段（简拼/轻度纠错）。
    fn append_mixed_cn_en_candidates(
        &self,
        raw: &str,
        display: &str,
        normalized: &str,
        at_ms: u64,
        result: &mut Vec<Candidate>,
    ) {
        let cfg = self.config();
        if !cfg.english_candidate || display.len() < 3 || display.len() > 64 {
            return;
        }
        if !display.bytes().all(|b| b.is_ascii_alphanumeric())
            || display.bytes().filter(|b| b.is_ascii_alphabetic()).count() < 2
        {
            return;
        }
        let n = normalized.len();
        if display.len() != n {
            return;
        }

        // 判断原纯中文首候选是否干净无纠错，以及是否为已知词构成的混简拼（保护已知简拼不被弱英文抢占首位）
        let top_chinese = result.iter().find(|c| !is_raw_candidate(c));
        let clean_chinese_top = top_chinese.is_some_and(|c| {
            c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && !c.words.is_empty()
                && c.words.iter().all(|w| w.known)
                && !is_mixed_jianpin(c)
        });
        let known_jianpin_top = top_chinese.is_some_and(|c| {
            c.features.typo_count == 0.0
                && !c.words.is_empty()
                && c.words.iter().all(|w| w.known)
                && (c.features.full_jianpin > 0.0 || c.features.prefix_completion > 0.0)
        });
        let known_typo_word_top = top_chinese.is_some_and(|c| {
            c.features.typo_count <= 1.0
                && !c.words.is_empty()
                && c.words.iter().all(|w| w.known)
                && c.words.iter().any(|w| w.text.chars().count() >= 2)
        });
        let single_known_chinese_word = clean_chinese_top
            && top_chinese.is_some_and(|c| c.words.len() == 1 && c.words[0].known);

        // 收集所有合法英文锚点边 `(start, end, text, strong, is_prefix, is_heuristic)`
        #[derive(Clone)]
        struct EnEdge {
            start: usize,
            end: usize,
            text: String,
            strong: bool,
            is_prefix: bool,
            is_heuristic: bool,
        }
        let mut anchors: Vec<EnEdge> = Vec::new();
        {
            let user_en_guard = self.user_english.read().ok();
            let en_dict_guard = self.english.read().ok();
            let en_sorted_guard = self.english_sorted.read().ok();
            let user_en = user_en_guard.as_deref();
            let en_dict = en_dict_guard.as_deref().map(|v| &**v);
            let en_sorted = en_sorted_guard.as_deref().map(|v| v.as_slice());

            // 整串本身是已知完整英文词（如 `Filename`/`Username`/`Python`）时不拆成中英混排（防 `File那么`）
            let whole_is_known_en = lookup_tech_english(normalized).is_some()
                || user_en.is_some_and(|m| {
                    m.get(normalized)
                        .is_some_and(|w| Self::is_learned_english_active(w, at_ms))
                })
                || en_dict.is_some_and(|m| m.contains_key(normalized));
            if whole_is_known_en {
                return;
            }

            for start in 0..n {
                let max_end = (start + 24).min(n);
                for end in (start + 2)..=max_end {
                    if start == 0 && end == n {
                        continue;
                    }
                    let en_lower = &normalized[start..end];
                    let en_disp = &display[start..end];
                    if let Some((en_text, strong, is_heuristic)) = self
                        .resolve_mixed_english_anchor(
                            en_disp, en_lower, start, display, at_ms, user_en, en_dict,
                        )
                    {
                        if (!strong || is_heuristic) && single_known_chinese_word {
                            continue;
                        }
                        anchors.push(EnEdge {
                            start,
                            end,
                            text: en_text,
                            strong,
                            is_prefix: false,
                            is_heuristic,
                        });
                    }
                }
                // 末尾英文前缀补全（仅针对非句首的末尾片段，句首纯英文已由 append_english_completions 处理）
                if start >= 2 && n - start >= 3 && n - start <= 16 {
                    let tail_lower = &normalized[start..n];
                    let tail_disp = &display[start..n];
                    let already_exact = anchors
                        .iter()
                        .any(|e| e.start == start && e.end == n && !e.is_prefix && !e.is_heuristic);
                    if !already_exact {
                        if let Some((completed, prefix_strong)) = self.resolve_mixed_trailing_prefix(
                            tail_disp, tail_lower, at_ms, user_en, en_sorted,
                        ) {
                            if prefix_strong || !single_known_chinese_word {
                                anchors.push(EnEdge {
                                    start,
                                    end: n,
                                    text: completed,
                                    strong: prefix_strong,
                                    is_prefix: true,
                                    is_heuristic: false,
                                });
                            }
                        }
                    }
                }
            }
        }
        if anchors.is_empty() {
            return;
        }

        // 预计算各纯字母区间的严格全拼连通性（仅针对出现为起点/终点的边界）
        let mut anchors_by_start: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for (idx, a) in anchors.iter().enumerate() {
            anchors_by_start[a.start].push(idx);
        }
        // 每个位置上只保留最有价值的若干锚点：词典锚点优先取更长，启发式大写锚点优先取更短（避免吞掉后续中文拼音）
        for bucket in &mut anchors_by_start {
            bucket.sort_by(|&i, &j| {
                let a = &anchors[i];
                let b = &anchors[j];
                a.is_heuristic
                    .cmp(&b.is_heuristic)
                    .then_with(|| b.strong.cmp(&a.strong))
                    .then_with(|| a.is_prefix.cmp(&b.is_prefix))
                    .then_with(|| {
                        if a.is_heuristic {
                            (a.end - a.start).cmp(&(b.end - b.start))
                        } else {
                            (b.end - b.start).cmp(&(a.end - a.start))
                        }
                    })
            });
            bucket.truncate(6);
        }

        // 计算精确全拼区间可达性：对每个可能作为中文段起点的位置，建一次子段音节图判断能到哪些终点
        let mut zh_starts: Vec<bool> = vec![false; n + 1];
        zh_starts[0] = true;
        for a in &anchors {
            zh_starts[a.end] = true;
        }
        let mut zh_ends: Vec<bool> = vec![false; n + 1];
        zh_ends[n] = true;
        for a in &anchors {
            zh_ends[a.start] = true;
        }

        // strict_zh_reach[u] 保存从 u 出发严格全拼可达的终点列表
        let mut strict_zh_reach: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        for u in 0..n {
            if !zh_starts[u] {
                continue;
            }
            // 找到从 u 开始的最长纯字母段，避免含数字时 parse 失败
            let alpha_end = normalized[u..]
                .bytes()
                .position(|b| !b.is_ascii_alphabetic())
                .map(|off| u + off)
                .unwrap_or(n);
            if alpha_end <= u {
                continue;
            }
            let Ok(parsed) = parse(&normalized[u..alpha_end]) else {
                continue;
            };
            if parsed.len() != alpha_end - u {
                continue;
            }
            let graph = SyllableGraph::build(
                &parsed,
                GraphOptions {
                    mode: GraphMode::Full,
                    allow_erhua: true,
                    typo: false,
                    completion: false,
                },
            );
            let seg_len = alpha_end - u;
            let mut reach = vec![false; seg_len + 1];
            reach[0] = true;
            for p in 0..seg_len {
                if !reach[p] {
                    continue;
                }
                for e in graph.edges_from(p) {
                    if !e.typo && e.completion == 0 && e.end <= seg_len {
                        reach[e.end] = true;
                    }
                }
            }
            for v in (u + 1)..=alpha_end {
                if !zh_ends[v] || !reach[v - u] {
                    continue;
                }
                if v - u == 1 && !matches!(&normalized[u..v], "a" | "e" | "o") {
                    continue;
                }
                strict_zh_reach[u].push(v);
            }
        }

        #[derive(Clone)]
        enum MixedSeg {
            Zh(usize, usize, bool), // (start, end, is_strict)
            En(usize),              // index into anchors
        }

        #[derive(Clone)]
        struct MixedPath {
            segs: Vec<MixedSeg>,
            en_count: usize,
            strong_count: usize,
            known_en_chars: usize,
            heuristic_en_chars: usize,
            prefix_count: usize,
            relaxed_zh_count: usize,
            last_is_en: bool,
        }

        impl MixedPath {
            fn rank_key(&self) -> (usize, usize, usize, usize, usize, usize, usize) {
                // 越大越好：优先严格中文 -> 强锚点多 -> 非前缀补全 -> 启发式未知英文越短越好（不吞中文）-> 词典英文越长越好
                (
                    usize::MAX - self.relaxed_zh_count,
                    self.strong_count,
                    usize::MAX - self.prefix_count,
                    usize::MAX - self.heuristic_en_chars,
                    self.known_en_chars,
                    usize::MAX - self.en_count,
                    usize::MAX - self.segs.len(),
                )
            }
        }

        let run_dp = |allow_relaxed_zh: bool| -> Vec<MixedPath> {
            let mut dp: Vec<Vec<MixedPath>> = vec![Vec::new(); n + 1];
            dp[0].push(MixedPath {
                segs: Vec::new(),
                en_count: 0,
                strong_count: 0,
                known_en_chars: 0,
                heuristic_en_chars: 0,
                prefix_count: 0,
                relaxed_zh_count: 0,
                last_is_en: false,
            });
            for u in 0..n {
                if dp[u].is_empty() {
                    continue;
                }
                let states = dp[u].clone();
                // 1) 走英文锚点边（不连续走两个英文锚点；最多 4 段英文）
                for &a_idx in &anchors_by_start[u] {
                    let a = &anchors[a_idx];
                    if allow_relaxed_zh && !a.strong {
                        continue;
                    }
                    for st in &states {
                        if st.last_is_en || st.en_count >= 4 {
                            continue;
                        }
                        if a.start == 0 && a.end == n {
                            continue;
                        }
                        let mut next = st.clone();
                        next.segs.push(MixedSeg::En(a_idx));
                        next.en_count += 1;
                        if a.strong {
                            next.strong_count += 1;
                        }
                        let seg_len = a.end - a.start;
                        if a.is_heuristic {
                            next.heuristic_en_chars += seg_len;
                        } else {
                            next.known_en_chars += seg_len;
                        }
                        if a.is_prefix {
                            next.prefix_count += 1;
                        }
                        next.last_is_en = true;
                        dp[a.end].push(next);
                    }
                }
                // 2) 走严格中文段
                for &v in &strict_zh_reach[u] {
                    for st in &states {
                        if !st.segs.is_empty() && !st.last_is_en {
                            continue;
                        }
                        let mut next = st.clone();
                        next.segs.push(MixedSeg::Zh(u, v, true));
                        next.last_is_en = false;
                        dp[v].push(next);
                    }
                }
                // 3) 若开启宽松回退，允许在纯字母区间走宽松中文段（长度 2..=16 且未在严格列表中）
                if allow_relaxed_zh {
                    let alpha_end = normalized[u..]
                        .bytes()
                        .position(|b| !b.is_ascii_alphabetic())
                        .map(|off| u + off)
                        .unwrap_or(n);
                    for v in (u + 2)..=alpha_end.min(u + 16) {
                        if !zh_ends[v] || strict_zh_reach[u].contains(&v) {
                            continue;
                        }
                        for st in &states {
                            if !st.segs.is_empty() && !st.last_is_en {
                                continue;
                            }
                            if st.relaxed_zh_count >= 1 {
                                continue;
                            }
                            let mut next = st.clone();
                            next.segs.push(MixedSeg::Zh(u, v, false));
                            next.relaxed_zh_count += 1;
                            next.last_is_en = false;
                            dp[v].push(next);
                        }
                    }
                }
                // 每个后继节点按 `last_is_en` 分桶各保留 Top 3，避免 En 结尾路径挤掉可继续接 En 的 Zh 结尾路径
                for v in (u + 1)..=n {
                    if dp[v].len() > 6 {
                        let (mut en_tail, mut zh_tail): (Vec<MixedPath>, Vec<MixedPath>) =
                            dp[v].drain(..).partition(|p| p.last_is_en);
                        en_tail.sort_by(|a, b| b.rank_key().cmp(&a.rank_key()));
                        en_tail.truncate(3);
                        zh_tail.sort_by(|a, b| b.rank_key().cmp(&a.rank_key()));
                        zh_tail.truncate(3);
                        dp[v].extend(en_tail);
                        dp[v].extend(zh_tail);
                    }
                }
            }
            let mut finished: Vec<MixedPath> = dp[n]
                .drain(..)
                .filter(|p| p.en_count >= 1 && p.segs.len() >= 2)
                .collect();
            finished.sort_by(|a, b| b.rank_key().cmp(&a.rank_key()));
            finished.truncate(4);
            finished
        };

        let mut paths = run_dp(false);
        if paths.is_empty() && !clean_chinese_top {
            paths = run_dp(true);
        }
        if paths.is_empty() {
            return;
        }

        let mut zh_cache: HashMap<(usize, usize, bool), Option<Candidate>> = HashMap::new();
        let mut built: Vec<(Candidate, bool, usize, usize, usize)> = Vec::new();
        let mut seen_texts: std::collections::HashSet<String> =
            result.iter().map(|c| c.text.clone()).collect();

        for path in paths {
            let mut text = String::new();
            let mut pinyin_parts: Vec<String> = Vec::new();
            let mut words: Vec<CandidateWord> = Vec::new();
            let mut zh_score = 0.0f64;
            let mut ok = true;

            for seg in &path.segs {
                match *seg {
                    MixedSeg::Zh(s, e, is_strict) => {
                        let cached = zh_cache.entry((s, e, is_strict)).or_insert_with(|| {
                            if is_strict {
                                self.decode_clean_chinese_top1(&normalized[s..e])
                            } else {
                                self.decode_relaxed_chinese_top1(&normalized[s..e])
                            }
                        });
                        let Some(c) = cached.as_ref() else {
                            ok = false;
                            break;
                        };
                        text.push_str(&c.text);
                        if !c.pinyin.is_empty() {
                            pinyin_parts.push(c.pinyin.clone());
                        }
                        zh_score += c.score;
                        words.extend(c.words.clone());
                    }
                    MixedSeg::En(a_idx) => {
                        let en_text = &anchors[a_idx].text;
                        text.push_str(en_text);
                        let en_py = en_text.to_ascii_lowercase();
                        pinyin_parts.push(en_py.clone());
                        words.push(CandidateWord {
                            text: en_text.clone(),
                            pinyin: en_py,
                            freq: 100_000.0,
                            known: true,
                        });
                    }
                }
            }
            if !ok || !seen_texts.insert(text.clone()) {
                continue;
            }
            let all_strong = path.strong_count == path.en_count && path.relaxed_zh_count == 0;
            let cand = Candidate {
                text,
                pinyin: pinyin_parts.join(" "),
                score: zh_score,
                features: Feature {
                    coverage_score: 1.0,
                    ..Feature::default()
                },
                words,
                consumed: raw.len(),
            };
            built.push((
                cand,
                all_strong,
                path.heuristic_en_chars,
                path.known_en_chars,
                path.prefix_count,
            ));
        }
        if built.is_empty() {
            return;
        }
        built.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.4.cmp(&b.4))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.0.score.total_cmp(&a.0.score))
        });
        built.truncate(2);

        let max = cfg.max_candidates.max(1);
        let top_is_strong = built[0].1;
        // 弱英文锚点（如普通小写 3~4 字母 english.txt 词或普通前缀）
        // 绝不抢占合法中文整句、混简拼或 1 处纠错整词的第 1 位；纯中文长句干净时只保留强锚点。
        if !top_is_strong && clean_chinese_top && normalized.len() >= 10 {
            return;
        }
        // 判断首选混排锚点是否为显式大写/含数字/科技词/已学英文，而非纯小写普通 english.txt 词
        let top_has_explicit_or_tech = built[0].0.words.iter().any(|w| {
            w.text.is_ascii()
                && (w.text.bytes().any(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    || lookup_tech_english(&w.text.to_ascii_lowercase()).is_some()
                    || self.user_english.read().is_ok_and(|u| {
                        u.get(&w.text.to_ascii_lowercase())
                            .is_some_and(|e| Self::is_learned_english_active(e, at_ms))
                    }))
        });
        let protected_zh_top = clean_chinese_top || known_jianpin_top || known_typo_word_top;
        let mut insert_at = if !protected_zh_top {
            0
        } else if !clean_chinese_top && top_is_strong && top_has_explicit_or_tech {
            0
        } else if top_is_strong {
            1.min(result.len())
        } else {
            2.min(result.len())
        };
        for (mut cand, _, _, _, _) in built {
            if insert_at >= max || insert_at > result.len() {
                break;
            }
            cand.score = match (
                insert_at.checked_sub(1).and_then(|i| result.get(i)),
                result.get(insert_at),
            ) {
                (None, None) => -1.0,
                (None, Some(next)) => next.score + 1.0,
                (Some(prev), None) => prev.score - 0.5,
                (Some(prev), Some(next)) => (prev.score + next.score) / 2.0,
            };
            result.insert(insert_at, cand);
            insert_at += 1;
            if result.len() > max {
                if let Some(drop_idx) = result[insert_at..]
                    .iter()
                    .rposition(|c| !is_raw_candidate(c))
                    .map(|rel| insert_at + rel)
                {
                    result.remove(drop_idx);
                } else {
                    result.pop();
                }
            }
        }
    }

    fn query_shuangpin(&self, graph: &SyllableGraph, at_ms: u64) -> Result<Vec<Candidate>> {
        let fuzzy = self.config().fuzzy;
        let mut found = self.query_once(graph, at_ms, fuzzy)?;
        if graph.edges_from(0).iter().any(|edge| edge.completion > 0) {
            self.keep_exact_syllable(graph, &mut found, at_ms, fuzzy)?;
        }
        Ok(found)
    }

    /// 单条全拼输入的完整查询（精确 + 可选模糊音）。
    ///
    /// 模糊音视图里精确读音和模糊读音都有（模糊词扣 `fuzzy_penalty`），一次搜索就够了，
    /// 两种读音的词按各自的分数排在一起。
    fn query_plain(
        &self,
        normalized: &str,
        completion: bool,
        at_ms: u64,
    ) -> Result<Vec<Candidate>> {
        self.run_query(normalized, at_ms, self.config().fuzzy, completion)
    }

    /// 跑一次查询；fuzzy=true 时精确读音和模糊音读音的词一起搜。
    ///
    /// 末音节补全（zhongg -> 中国、zhonggu -> 中国）和纠错都做成了音节图里的边，
    /// 一次搜索就能同时给出精确、补全、纠错三类候选。
    fn run_query(
        &self,
        normalized: &str,
        at_ms: u64,
        fuzzy: bool,
        completion: bool,
    ) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let parsed = parse(normalized)?;
        if parsed.is_empty() {
            return Ok(Vec::new());
        }
        let typo = cfg.typo_correction && !cfg.shuangpin;
        let spatial_snapshot = if typo {
            self.spatial_keys
                .read()
                .ok()
                .filter(|v| !v.is_empty() && v.len() == parsed.len())
                .map(|v| v.clone())
        } else {
            None
        };
        // 长句纯正确拼音快路径：当输入 >= 8 字节且无触屏边缘空间备选时，先尝试轻量无纠错精确图；
        // 仅当首选全部由已知词构成、不存在连续单字碎拼、无孤立 a/e/o 拆裂且平均词长 >= 1.75 时，
        // 才跳过 O(N^2) 纠错建图；像 `woxiangchimiabao`（我 想 吃 米 啊 包）这类恰好可切但碎单字硬拼的误输入，
        // 会立刻回退到完整纠错图完成纠错。
        if typo && normalized.len() >= 8 && spatial_snapshot.is_none() {
            let exact_only = SyllableGraph::build(
                &parsed,
                GraphOptions {
                    mode: GraphMode::Full,
                    allow_erhua: true,
                    typo: false,
                    completion,
                },
            );
            if exact_only.has_exact_path() && exact_only.has_path_without_medial_erhua(true) {
                let mut found = self.query_once(&exact_only, at_ms, fuzzy)?;
                self.keep_exact_syllable(&exact_only, &mut found, at_ms, fuzzy)?;
                if !fuzzy && cfg.fuzzy_fallback && !cfg.shuangpin {
                    self.fuzzy_fallback(&exact_only, &mut found);
                }
                let clean_top = found.first().is_some_and(|c| {
                    if c.words.is_empty() || !c.words.iter().all(|w| w.known) {
                        return false;
                    }
                    let mut total_chars = 0usize;
                    let mut prev_single = false;
                    for w in &c.words {
                        let clen = w.text.chars().count();
                        total_chars += clen;
                        if clen == 1 {
                            if prev_single || matches!(w.pinyin.as_str(), "a" | "e" | "o") {
                                return false;
                            }
                            prev_single = true;
                        } else {
                            prev_single = false;
                        }
                    }
                    // 平均词长 >= 1.75（4 * total_chars >= 7 * words.len()），确保主体为多字整词
                    total_chars * 4 >= c.words.len() * 7
                });
                if clean_top {
                    return Ok(found);
                }
            }
        }
        let full = SyllableGraph::build_with_spatial(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo,
                completion,
            },
            spatial_snapshot.as_deref().unwrap_or(&[]),
        );
        // 不靠补全、纠错就能完整解析：直接用全拼。
        // 但能切成音节不等于词库里有词：hm、hng 这类叹词音节词库不收，以前只给出原样的 hm，
        // 打 hm（后面、好吗）一个中文候选都没有。一个认识的词都凑不出来就接着试简拼。
        // 只有把句中的 r 当儿化才切得开的（shurfa 的 shur'fa）也要接着试简拼：那个 r 多半是
        // 「入」的声母（shu r fa -> 输入法，#330），两边按分数比。花儿好（huarhao）这种照旧比得过。
        let mut full_found = None;
        if full.has_exact_path() {
            let mut found = self.query_once(&full, at_ms, fuzzy)?;
            self.keep_exact_syllable(&full, &mut found, at_ms, fuzzy)?;
            if !fuzzy && cfg.fuzzy_fallback && !cfg.shuangpin {
                self.fuzzy_fallback(&full, &mut found);
            }
            let any_known = found.iter().any(|c| !c.words.is_empty() && c.words.iter().all(|w| w.known));
            if !cfg.jianpin_fallback || (any_known && full.has_path_without_medial_erhua(true)) {
                return Ok(found);
            }
            full_found = Some(found);
        }
        // 否则简拼（zg、jzm）、全拼混简拼（kyi、yongzwen）与全拼补全/纠错都试，按分数合并
        let mut merged: Vec<Candidate> = Vec::new();
        if cfg.jianpin_fallback {
            if let Some(jianpin) = abbrev_graph(&parsed, full.has_path_without_medial_erhua(false)) {
                let mut found = self.query_once(&jianpin, at_ms, fuzzy)?;
                if jianpin.mode() == GraphMode::Mixed {
                    // 混简拼里拿声母、单个字母兜底凑出来的（h e l l o -> "hello"）没有意义
                    found.retain(|c| c.words.iter().all(|w| w.known));
                }
                merged.extend(found);
            }
        }
        if let Some(found) = full_found {
            merged.extend(found);
        } else if full.has_complete_path() {
            merged.extend(self.query_once(&full, at_ms, fuzzy)?);
        }
        let mut result = dedupe_by_text(merged);
        result.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        result.truncate(cfg.max_candidates.max(1));
        Ok(result)
    }

    /// 输入正好是一个完整音节，但束搜索的名额全被补全出来的字占了、本音节的字一个也没留下时
    /// （lia：lian、liang、liao 的字几百个，「俩」只有词频 99，以前排第 60 个；dia 的「嗲」也是），
    /// 只按这个音节（不补全、不纠错）再搜一遍，把本音节不是生僻字的字补进来，
    /// 再照 [`exact_syllable_first`] 排在补全出来的字前面（和 den 的「扽」、nou 的「耨」一样）。
    ///
    /// 束搜索里已经有本音节的字时什么都不做，多花的只是很少见的这一种输入上的一次单音节搜索。
    fn keep_exact_syllable(
        &self,
        graph: &SyllableGraph,
        found: &mut Vec<Candidate>,
        at_ms: u64,
        fuzzy: bool,
    ) -> Result<()> {
        let n = graph.len();
        let one_syllable = graph.edges_from(0).iter().any(|e| {
            e.end == n
                && !e.typo
                && e.completion == 0
                && matches!(e.kind, EdgeKind::Full { erhua: false, .. })
        });
        let exact_char = |c: &Candidate| {
            c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.words.len() == 1
                && c.words[0].known
                && !c.pinyin.contains(' ')
        };
        if !one_syllable || found.iter().any(exact_char) {
            return Ok(());
        }
        let exact = SyllableGraph::build(
            graph.input(),
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: false,
                typo: false,
                completion: false,
            },
        );
        let mut extra: Vec<Candidate> = self
            .query_once(&exact, at_ms, fuzzy)?
            .into_iter()
            .filter(|c| exact_char(c) && !is_rare_char(c))
            .filter(|c| !found.iter().any(|f| f.text == c.text))
            .collect();
        if extra.is_empty() {
            return Ok(());
        }
        // 放在最前面，分数抬到刚好高过原来的第一名：原来那些候选之间的分差不动
        // （compose_candidates 按分差判断硬凑的整句）；不再整体走 exact_syllable_first，
        // 它会把换切法凑出来的整句（li | a 的「理啊」）也当成本音节的提到前面
        if let Some(top) = found.first().map(|c| c.score) {
            let k = extra.len();
            for (i, c) in extra.iter_mut().enumerate() {
                c.score = top + 1e-3 * (k - i) as f64;
            }
        }
        found.splice(0..0, extra);
        found.truncate(self.config().max_candidates.max(1));
        Ok(())
    }

    /// 模糊音关着时的兜底：精确读音的第一名偏弱（几个词硬凑的、纠错或补全出来的），
    /// 而输入按模糊音读是个常用词（yingai -> 应该、shengme -> 什么、zidao -> 知道、
    /// penyou -> 朋友）时，把这个词（最多两个）加进候选，比第一名高出
    /// [`FUZZY_FALLBACK_LEAD`] 才加。
    ///
    /// 只查 2–4 个音节的精确切分，每种切分一次模糊查表，不再跑一遍束搜索。
    fn fuzzy_fallback(&self, graph: &SyllableGraph, found: &mut Vec<Candidate>) {
        let weak = found.first().is_none_or(|c| {
            c.words.len() >= 2
                || c.features.typo_count > 0.0
                || c.features.prefix_completion > 0.0
                || c.words.iter().any(|w| !w.known)
        });
        let syllables = found
            .first()
            .map_or(0, |c| c.pinyin.split_whitespace().count());
        if !weak || !(2..=4).contains(&syllables) {
            return;
        }
        let cfg = self.config();
        let lm_arc = self.lm();
        let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
        let view = FuzzyLexicon::new(
            self.lexicon.as_ref(),
            cfg.fuzzy_groups,
            cfg.fuzzy_penalty,
        );
        // 接着前文打时第一个词不在句首，和精确候选一样不加句首分
        let mid_sentence = !self.context().trim().is_empty();
        let mut segmentations = Vec::new();
        exact_segmentations(graph, 0, 4, &mut Vec::new(), &mut segmentations);
        let mut extra: Vec<Candidate> = Vec::new();
        for segmentation in segmentations.iter().filter(|s| (2..=4).contains(&s.len())) {
            let query: Vec<SyllableQuery> = segmentation.iter().map(|e| e.query()).collect();
            let exact = self.lexicon.lookup_common(&query);
            let pinyin = query.iter().map(|q| q.display()).collect::<Vec<_>>().join(" ");
            for entry in view.lookup_common(&query) {
                // 精确读音也有这个词、而且更常用：不是靠模糊音才有的
                if exact.iter().any(|e| e.word == entry.word && e.freq >= entry.freq) {
                    continue;
                }
                if found.iter().chain(&extra).any(|c| c.text == entry.word) {
                    continue;
                }
                let lm = if mid_sentence { 0.0 } else { lm_arc.score(None, &entry.word) };
                let feature = Feature {
                    coverage_score: 1.0,
                    lm_score_with_previous_txt: lm as f32,
                    fuzzy: true,
                    ..Feature::default()
                };
                let score = -view.cost(&entry)
                    + cfg.beam.lm_weight * lm
                    + self.ranker.base_score(&feature) as f64;
                if score < top + FUZZY_FALLBACK_LEAD {
                    continue;
                }
                extra.push(Candidate {
                    text: entry.word.clone(),
                    pinyin: pinyin.clone(),
                    score,
                    features: feature,
                    words: vec![CandidateWord {
                        text: entry.word.clone(),
                        pinyin: pinyin.clone(),
                        freq: entry.freq,
                        known: true,
                    }],
                    consumed: 0,
                });
            }
        }
        if extra.is_empty() {
            return;
        }
        extra.sort_by(|a, b| b.score.total_cmp(&a.score));
        extra.truncate(2);
        found.extend(extra);
        found.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.text.cmp(&b.text)));
        found.truncate(cfg.max_candidates.max(1));
    }

    fn query_once(&self, graph: &SyllableGraph, at_ms: u64, fuzzy: bool) -> Result<Vec<Candidate>> {
        self.query_once_with_max_typos(graph, at_ms, fuzzy, None)
    }

    fn query_once_with_max_typos(
        &self,
        graph: &SyllableGraph,
        at_ms: u64,
        fuzzy: bool,
        max_typos_override: Option<usize>,
    ) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let base_lm = self.lm();
        // fuzzy 时用包装视图：精确读音之外再加上模糊音读音的词。
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                cfg.fuzzy_groups,
                cfg.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let start = self.start_word();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        // 接着前文打：第一个词不在句首，不加句首分（上文搭配由排序特征 context_bigram_score 管）
        let mid_sentence = !self.context().trim().is_empty();
        let lm = LearnedLm {
            base: base_lm.as_ref(),
            pairs: &pairs,
            start: start.as_deref(),
            at_ms,
            mid_sentence,
        };
        let beam_cfg_owned;
        let beam_cfg = if let Some(limit) = max_typos_override {
            beam_cfg_owned = BeamConfig {
                max_typos: limit,
                ..cfg.beam.clone()
            };
            &beam_cfg_owned
        } else {
            &cfg.beam
        };
        let mut paths = beam_search(graph, lexicon, &lm, beam_cfg);
        drop(pairs);
        if paths.is_empty() {
            return Ok(Vec::new());
        }

        // 有完整覆盖路径时只保留完整覆盖，避免 西an / xi安 这类半拼音候选。
        // 否则退而求其次，保留有部分词典命中的路径；全未登录时保留兜底路径。
        if paths.iter().any(|p| p.coverage >= 1.0) {
            paths.retain(|p| p.coverage >= 1.0);
        } else if paths.iter().any(|p| p.coverage > 0.0) {
            paths.retain(|p| p.coverage > 0.0);
        }

        let best_score = paths
            .iter()
            .map(|p| p.score)
            .fold(f64::NEG_INFINITY, f64::max);

        let as_typed: Vec<Option<usize>> = paths.iter().map(typed_reading_typos).collect();
        let nnlm = self.nnlm_scores(&paths, &as_typed);
        let mut candidates: Vec<Candidate> = paths
            .into_iter()
            .zip(nnlm)
            .map(|(path, nnlm)| self.make_candidate(path, best_score, at_ms, nnlm))
            .collect();
        typed_reading_first(&mut candidates, &as_typed);

        let mut deduped = dedupe_by_text(candidates);
        deduped.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        let mut deduped = exact_syllable_first(deduped);
        deduped.truncate(cfg.max_candidates.max(1));
        Ok(deduped)
    }

    /// 每条路径的神经语言模型特征：log P(整句 | 光标前的文本) 减去这批里最好的那条，≤ 0。
    ///
    /// 只算束搜索分数最高的 `nnlm_rerank` 条（模型一步约 1 ms，同一前缀会缓存）；
    /// 其余的给比算过的最差那条还低一点的值。没有模型时全是 0。
    ///
    /// 「最好的那条」只在纠错最少的「照着打的字母读」的路径里挑（`typed`，见 [`typed_reading_typos`]）：
    /// 接着「我本地」打 `cehao`，模型觉得「的好」比「测好」顺得多，拿「的好」当基准的话，
    /// 「测好」这些没纠错的整句全被扣掉十几分，反倒输给没让模型打分的生僻词。
    /// 比基准还顺的纠错路径记 0，不加分。
    fn nnlm_scores(&self, paths: &[BeamPath], typed: &[Option<usize>]) -> Vec<f32> {
        let mut out = vec![0.0f32; paths.len()];
        let limit = self.config().nnlm_rerank;
        if limit == 0 || paths.len() < 2 {
            return out;
        }
        let Some(model) = self.nnlm.read().ok().and_then(|m| m.clone()) else {
            return out;
        };
        let mut order: Vec<usize> = (0..paths.len()).collect();
        order.sort_by(|&a, &b| paths[b].score.total_cmp(&paths[a].score));
        // 没有上文时只给长输入重排：单独一个词（kexue、jieran）时字级模型只会比较「哪串字常见」，
        // 盖过词库对整词的判断；几个词连起来顺不顺才是它擅长的。见 NNLM_MIN_SYLLABLES
        let left_ctx = self.context();
        let right_ctx = self.right_context();
        let right_tokens = model.right_context_tokens(&right_ctx, MAX_RIGHT_SCORE_CHARS);
        let syllables: usize = paths[order[0]]
            .words
            .iter()
            .map(|w| w.pinyin.split_whitespace().count())
            .sum();
        if syllables < NNLM_MIN_SYLLABLES && left_ctx.trim().is_empty() && right_tokens.is_empty() {
            return out;
        }
        // 长输入里一半以上的音节是只打了声母、纠错出来或词库不认识的（sdsjdsdsd、asdfghjkl 这类乱按）：
        // 束搜索的整句是硬凑的，字级模型挑哪串更顺也没有意义，每键却要多算几十个字（#227）。
        // 短输入（带前后文时也会重排）照算，代价小
        if syllables >= NNLM_MIN_SYLLABLES && weak_syllables(&paths[order[0]]) * 2 > syllables {
            return out;
        }
        // 无前后文且首选束搜索得分大幅领先次选（> 10.5 对数概率）时，NNLM 不会翻盘，跳过省算力
        if left_ctx.trim().is_empty()
            && right_tokens.is_empty()
            && paths[order[0]].typos == 0
            && paths[order[1]].typos == 0
            && (paths[order[0]].score - paths[order[1]].score) > 10.5
        {
            return out;
        }
        let picked = nnlm_picks(paths, &order, limit);
        let context = model.context_tokens(&left_ctx);
        let texts: Vec<&str> = picked.iter().map(|&i| paths[i].text.as_str()).collect();
        let left_scores = model.score_many(&context, &texts);
        let mut scored: Vec<(usize, f64)> = picked.iter().copied().zip(left_scores).collect();
        if !right_tokens.is_empty() && !scored.is_empty() {
            // 两阶段右文重排：仅对左文综合靠前的候选计算 3 字右文续接
            let mut top_pos: Vec<usize> = (0..scored.len()).collect();
            top_pos.sort_by(|&a, &b| {
                let sa = paths[scored[a].0].score + 1.5 * scored[a].1;
                let sb = paths[scored[b].0].score + 1.5 * scored[b].1;
                sb.total_cmp(&sa)
            });
            top_pos.truncate(RIGHT_RERANK_TOP.min(limit));
            let top_texts: Vec<&str> = top_pos
                .iter()
                .map(|&p| paths[scored[p].0].text.as_str())
                .collect();
            let split = model.score_many_split_right(&context, &top_texts, &right_tokens);
            let mut min_right = f64::INFINITY;
            for (&pos, &(_, rs)) in top_pos.iter().zip(split.iter()) {
                scored[pos].1 += RIGHT_CONTEXT_WEIGHT * rs;
                if rs < min_right {
                    min_right = rs;
                }
            }
            let fallback_right = if min_right.is_finite() {
                RIGHT_CONTEXT_WEIGHT * min_right - 1.0
            } else {
                0.0
            };
            for (pos, entry) in scored.iter_mut().enumerate() {
                if !top_pos.contains(&pos) {
                    entry.1 += fallback_right;
                }
            }
        }
        let max_of = |it: &mut dyn Iterator<Item = f64>| it.fold(f64::NEG_INFINITY, f64::max);
        let fewest = typed.iter().flatten().copied().min();
        let typed_best = max_of(
            &mut scored
                .iter()
                .filter(|s| fewest.is_some() && typed.get(s.0).copied().flatten() == fewest)
                .map(|s| s.1),
        );
        let best = if typed_best.is_finite() {
            typed_best
        } else {
            max_of(&mut scored.iter().map(|s| s.1))
        };
        let worst = scored.iter().map(|s| s.1).fold(f64::INFINITY, f64::min);
        for &(i, s) in &scored {
            out[i] = (s - best).clamp(-NNLM_FLOOR, 0.0) as f32;
        }
        let rest = ((worst - best) - 2.0).max(-NNLM_FLOOR) as f32;
        for &i in order.iter().skip(picked.len()) {
            out[i] = rest;
        }
        out
    }

    /// 词级语言模型下，光标前的文字接这个词的分数（上文排序特征）。
    ///
    /// 上文末尾 1–4 个字里，模型认识的每个后缀都当一次前一个词，取最高分。以前只试「整段上文」
    /// 和「最后一个字」：整段上文模型不认识时得 0，反倒把负分抹平了（「今天我」碰巧正常、「我」不正常）。
    ///
    /// 「后缀 + 这个词」本身是模型里的一个词时（我 + 要 = 我要、不 + 知道 = 不知道），
    /// 语料分词时它们被并成了一个词，这个搭配从没被计过数，模型给的是「没见过」的负分，
    /// 还不如偶然见过几次的「我腰」「我悔」。这时按见过的常用搭配算，至少给 [`MERGED_PAIR_SCORE`]。
    fn word_lm_context_score(&self, context: &str, word: &str) -> f32 {
        let lm = self.lm();
        let mut chars: Vec<char> = context.chars().rev().take(4).collect();
        chars.reverse();
        let merged_floor = MERGED_PAIR_SCORE;
        let mut best: Option<f64> = None;
        for n in 1..=chars.len().min(4) {
            let prev: String = chars[chars.len() - n..].iter().collect();
            if lm.knows_word(&prev) == Some(true) {
                let s = lm.score(Some(&prev), word);
                best = Some(best.map_or(s, |b| b.max(s)));
            }
            if lm.knows_word(&format!("{prev}{word}")) == Some(true) {
                best = Some(best.map_or(merged_floor, |b| b.max(merged_floor)));
            }
        }
        best.unwrap_or(0.0) as f32
    }

    fn make_candidate(&self, path: BeamPath, best_score: f64, at_ms: u64, nnlm: f32) -> Candidate {
        let mut feature = self.make_feature(&path, best_score, at_ms);
        feature.head_word_nnlm = nnlm;
        // 单个音节打全时只有一个字：句首 LM 分反映的是语料里谁常出现在句首，
        // 没有上下文时不该压过字频（否则 he 会先出「何」）；此时同样跳过 LTR 树残差，
        // 保持无上下文单字纯按字频与历史热度排序。
        let single_word = path.words.len() == 1 && path.words[0].syllable_count == 1;
        // 接着前文打时句首分本来就没加（见 run_query 的 mid_sentence），不用再减
        let mid_sentence = !self.context().trim().is_empty();
        let score = if single_word && !mid_sentence {
            let lm = self.lm();
            let start = lm.score(None, &path.words[0].text);
            let rank_score = self.ranker.base_score(&feature) as f64;
            path.score - self.config().beam.lm_weight * start + rank_score
        } else {
            let rank_score = self.ranker.score(&feature) as f64;
            path.score + rank_score
        };
        Candidate {
            text: path.text,
            pinyin: path.pinyin,
            score,
            features: feature,
            words: path
                .words
                .into_iter()
                .map(|w| CandidateWord {
                    text: w.text,
                    pinyin: w.pinyin,
                    freq: w.freq,
                    known: w.known,
                })
                .collect(),
            consumed: 0,
        }
    }

    fn make_feature(&self, path: &BeamPath, best_score: f64, at_ms: u64) -> Feature {
        // 历史：整句命中与末词命中都算。
        //
        // 排序用热度（30 天半衰期衰减后的次数，取 ln(1+热度)），见 [`learn`]。
        // 末词只算多字词，而且算一半：选过「种地」，「我想种地」也该靠前；
        // 选过「你」不能把所有以「你」结尾的整句都抬上来。
        // 单字按读音（[`learn::entry_for_reading`]）：用 he 选的「和」不算到 huo 的「和」上（#318）。
        let reading = match path.words.as_slice() {
            [word] if !word.jianpin && word.abbrev == 0 && word.completion == 0 => Some(word.pinyin.as_str()),
            _ => None,
        };
        // 单次读锁取出全部历史特征，保证同一候选快照一致且减少锁竞争
        let (history_hot_val, picked, tail_heat, history_count, history_time_diff) = self
            .history
            .read()
            .ok()
            .map(|history| {
                let exact_entry = learn::entry_for_reading(&history, &path.text, reading);
                let exact = exact_entry
                    .map(|e| crate::learn::decayed(e, at_ms))
                    .unwrap_or(0.0);
                let tail_entry = path.words.last().and_then(|w| history.get(&w.text)).copied();
                let tail = path
                    .words
                    .last()
                    .filter(|w| path.words.len() >= 2 && w.text.chars().count() >= 2)
                    .and_then(|_| tail_entry)
                    .map(|e| crate::learn::decayed(e, at_ms))
                    .unwrap_or(0.0);
                let merged = match (exact_entry, tail_entry) {
                    (Some(a), Some(b)) if b.count > a.count => b,
                    (Some(a), _) => a,
                    (None, Some(b)) => b,
                    (None, None) => HistoryEntry {
                        count: 0.0,
                        last_used_ms: at_ms,
                    },
                };
                let seconds = at_ms.saturating_sub(merged.last_used_ms) as f64 / 1000.0;
                (
                    (1.0 + exact + 0.5 * tail).ln() as f32,
                    exact as f32,
                    tail as f32,
                    merged.count as f32,
                    (1.0 + seconds).ln() as f32,
                )
            })
            .unwrap_or((0.0, 0.0, 0.0, 0.0, 0.0));

        // 上下文：用候选首词去查二元分。
        //
        // 取键要同时试「上一个词」和「上一个字」：词级 LM 用前者，
        // 字级 LM（例如从语料统计的字二元）用后者。中文上下文通常没有空格，
        // 只取 split_whitespace().last() 会把整段文本当成一个词，查不到任何 bigram。
        let lm = self.lm();
        let (with_context, context_bigram_score) = self
            .context
            .read()
            .map(|context| {
                let context = context.trim();
                let Some(candidate) = path.words.first() else {
                    return (0.0, 0.0);
                };
                if context.is_empty() {
                    return (0.0, 0.0);
                }
                if lm.knows_word(&candidate.text).is_some() {
                    return (1.0, self.word_lm_context_score(context, &candidate.text));
                }
                let mut best: Option<f32> = None;
                let mut consider = |prev: &str| {
                    if prev.is_empty() {
                        return;
                    }
                    let score = lm.score(Some(prev), &candidate.text) as f32;
                    best = Some(best.map_or(score, |b: f32| b.max(score)));
                };
                if let Some(word) = context.split_whitespace().last() {
                    consider(word);
                }
                let mut buf = [0u8; 4];
                if let Some(ch) = context.chars().last() {
                    consider(ch.encode_utf8(&mut buf));
                }
                (1.0, best.unwrap_or(0.0))
            })
            .unwrap_or((0.0, 0.0));

        let (user_word_rollback_score, raw_rollback_heat) = self
            .rollbacks
            .read()
            .ok()
            .and_then(|rb| rb.get(&path.text).copied())
            .map(|e| {
                let d = learn::decayed(e, at_ms);
                ((1.0 + d).ln() as f32, d as f32)
            })
            .unwrap_or((0.0, 0.0));

        // 补齐 6 个原恒为 0 的 WeType 排序特征：
        // - complete_count: 路径中经历前缀补全的词数
        // - other_completion: 混拼（非纯简拼）路径中的声母缩写音节总数，避免对纯简拼叠加双重扣分
        // - hot_val_conf: 统一在线性衰减尺度扣除回滚后的用户热度置信度 [0, 1)
        // - user_tail_conf: 句尾多字词的用户热度与会话话题置信度 [0, 1]
        // - context_flag: 0=无上文，1=有上文，2=有上文且命中正向二元搭配或会话话题
        // - force_emit: 精准命中的多字用户词或自定义词（O(1) contains 零分配）
        let complete_count = path.words.iter().filter(|w| w.completion > 0).count() as f32;
        let total_abbrev: usize = path.words.iter().map(|w| w.abbrev).sum();
        let total_syls: usize = path.words.iter().map(|w| w.syllable_count).sum();
        let other_completion = if !path.jianpin && total_abbrev > 0 && total_abbrev < total_syls {
            total_abbrev as f32
        } else {
            0.0
        };
        let eff_heat = (picked - 0.85 * raw_rollback_heat).max(0.0);
        let hot_val_conf = if eff_heat > 0.0 {
            eff_heat / (eff_heat + 2.0)
        } else {
            0.0
        };
        let topic_hit = self.session_topics.read().ok().is_some_and(|topics| {
            !topics.is_empty()
                && path
                    .words
                    .iter()
                    .any(|w| w.text.len() > 3 && topics.iter().any(|t| t == &w.text))
        });
        let user_tail_conf = ((if tail_heat > 0.0 {
            tail_heat / (tail_heat + 2.0)
        } else {
            0.0
        }) + if topic_hit { 0.25 } else { 0.0 })
        .min(1.0);
        let context_flag = if with_context <= 0.0 {
            if topic_hit {
                1.0
            } else {
                0.0
            }
        } else if context_bigram_score > 0.0 || topic_hit {
            2.0
        } else {
            1.0
        };
        let force_emit = if path.typos == 0
            && path.words.len() == 1
            && path.text.chars().count() >= 2
            && (self.lexicon.is_custom(&path.text) || self.lexicon.contains(&path.text))
        {
            1.0
        } else {
            0.0
        };

        let total_swaps: usize = path.words.iter().map(|w| w.swaps).sum();
        let has_abbrev = path.words.iter().any(|w| w.abbrev > 0);
        Feature {
            kind: if path.words.len() <= 1 { 0.0 } else { 1.0 },
            prob: (path.score - best_score).exp().clamp(0.0, 1.0) as f32,
            coverage_score: path.coverage,
            lm_score_with_previous_txt: path.lm_score as f32,
            full_jianpin: if path.jianpin || has_abbrev { 1.0 } else { 0.0 },
            ltr_valid: if self.ranker.has_ltr() { 1.0 } else { 0.0 },
            history_count,
            // 这个候选本身（整个文本）被选过的热度，不含末词命中
            history_use_count: picked,
            history_time_diff,
            history_hot_val,
            complete_count,
            other_completion,
            hot_val_conf,
            user_tail_conf,
            context_flag,
            force_emit,
            user_word_rollback_score,
            with_context,
            context_bigram_score,
            typo_count: path.typos as f32,
            prefix_completion: (path.completion as f32).min(3.0),
            typo: if path.typos > 0 { 1.0 } else { 0.0 },
            swap_only: path.typos == 1 && total_swaps == 1,
            // NNLM 在 make_candidate 里填。
            ..Feature::default()
        }
    }

    /// 记录最近一次查询的标准化输入与前若干候选（词库形态），用于自动关联简拼置顶与忽略回滚。
    fn record_query_snapshot(&self, raw: &str, result: &[Candidate], at_ms: u64) {
        let Some(key) = learn::normalize_pick_key(raw) else {
            return;
        };
        let traditional = self.config().traditional;
        let mut top = Vec::new();
        for c in result {
            if is_raw_candidate(c) {
                continue;
            }
            let plain = if traditional {
                let joined: String = c.words.iter().map(|w| w.text.as_str()).collect();
                if joined.is_empty() {
                    c.text.clone()
                } else {
                    joined
                }
            } else {
                c.text.clone()
            };
            if !plain.is_empty() && !top.contains(&plain) {
                top.push(plain);
                if top.len() >= 6 {
                    break;
                }
            }
        }
        if let Ok(mut slot) = self.last_query_snapshot.write() {
            *slot = Some((key, top, at_ms));
        }
    }

    /// 应用独立高频简拼优先索引（`jianpin_priority.tsv`）：
    /// - 仅对纯 2~4 字母非合法全拼简拼输入生效，绝不干扰合法全拼音节/全拼词；
    /// - 仅对当前已加载词库里真实存在的词条生效，避免小词库单测凭空注入词条；
    /// - 补回候选使用真实词频与单字母简拼读音串（与束搜索口径一致），不在本步提前截断以保留纠偏目标；
    /// - 在 `promote_picked` / `promote_key_picks` / 纠偏 / 退格降权之前执行，用户学习永远优先。
    fn apply_jianpin_priority(&self, normalized: &str, at_ms: u64, candidates: &mut Vec<Candidate>) {
        if !(2..=4).contains(&normalized.len())
            || !normalized.bytes().all(|b| b.is_ascii_lowercase())
            || self.is_plain_pinyin(normalized)
        {
            return;
        }
        let has_exact_full = candidates.iter().any(|c| {
            !is_raw_candidate(c)
                && c.features.full_jianpin == 0.0
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && !c.words.is_empty()
                && c.words.iter().all(|w| w.known)
        });
        if has_exact_full {
            return;
        }
        let entries = crate::jianpin_dict::JianpinPriority::global().lookup(normalized);
        if entries.is_empty() {
            return;
        }
        let floor_score = candidates
            .iter()
            .filter(|c| !is_raw_candidate(c))
            .map(|c| c.score)
            .fold(f64::INFINITY, f64::min);
        if !floor_score.is_finite() {
            return;
        }
        let top_score = candidates
            .iter()
            .filter(|c| !is_raw_candidate(c))
            .map(|c| c.score)
            .fold(f64::NEG_INFINITY, f64::max);
        let top_text: Option<String> = candidates
            .iter()
            .find(|c| !is_raw_candidate(c))
            .map(|c| c.text.clone());
        let min_nnlm: f32 = candidates
            .iter()
            .filter(|c| !is_raw_candidate(c))
            .map(|c| c.features.head_word_nnlm)
            .fold(f32::INFINITY, f32::min);
        let nnlm_limit = self.config().nnlm_rerank;
        let nnlm_enabled = nnlm_limit > 0;
        let nnlm_model = if nnlm_enabled {
            self.nnlm.read().ok().and_then(|m| m.clone())
        } else {
            None
        };
        let lm = self.lm();
        let jp_pinyin: String = normalized
            .bytes()
            .map(|b| (b as char).to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let mut ctx_cache: Option<String> = None;
        let mut nnlm_ctx_top: Option<Option<(Vec<u32>, f64)>> = None;
        let mut changed = false;
        for entry in entries {
            if let Some((idx, cand)) = candidates.iter_mut().enumerate().find(|(_, c)| {
                !is_raw_candidate(c) && c.features.typo_count == 0.0 && c.text == entry.word
            }) {
                let rb = cand.features.user_word_rollback_score as f64;
                if rb <= 0.01 {
                    cand.score += entry.boost;
                    // 仅当开启 nnlm_rerank 且该候选确因落到截断位后吃到最差 NNLM 地板分时，
                    // 才用真实 NNLM 相对分替换地板差值，不覆盖原有束搜索/词频差距也不重复计分。
                    if nnlm_enabled
                        && idx >= nnlm_limit
                        && min_nnlm < -0.5
                        && (cand.features.head_word_nnlm - min_nnlm).abs() < 0.05
                    {
                        let ctx_trimmed = ctx_cache
                            .get_or_insert_with(|| self.context().trim().to_string())
                            .as_str();
                        if !ctx_trimmed.is_empty() {
                            if let Some(model) = &nnlm_model {
                                let pair = nnlm_ctx_top.get_or_insert_with(|| {
                                    let top_w = top_text.as_deref()?;
                                    let toks = model.context_tokens(ctx_trimmed);
                                    let top_s = f64::from(model.score_many(&toks, &[top_w])[0]);
                                    Some((toks, top_s))
                                });
                                if let Some((ctx_toks, top_s)) = pair.as_ref() {
                                    let entry_s =
                                        f64::from(model.score_many(ctx_toks, &[entry.word])[0]);
                                    let rel_nnlm = (entry_s - *top_s).clamp(-NNLM_FLOOR, 0.0);
                                    let delta = rel_nnlm - f64::from(cand.features.head_word_nnlm);
                                    if delta > 0.0 {
                                        cand.score += 1.5 * delta;
                                        cand.features.head_word_nnlm = rel_nnlm as f32;
                                    }
                                }
                            }
                        }
                    }
                    changed = true;
                }
                continue;
            }
            // 未进入前 N 候选时，仅当当前词库确实收录该词才精准补回（取真实词频）
            let Some(real_freq) = self.exact_word_freq_in_lexicon(entry.word, entry.pinyin) else {
                continue;
            };
            let rb = self
                .rollbacks
                .read()
                .ok()
                .and_then(|m| m.get(entry.word).copied())
                .map(|e| (1.0 + learn::decayed(e, at_ms)).ln())
                .unwrap_or(0.0);
            if rb > 0.01 {
                continue;
            }
            let hist_heat = self.history_heat(entry.word, at_ms);
            let hist_hot = (1.0 + hist_heat).ln();
            let ctx_trimmed = ctx_cache
                .get_or_insert_with(|| self.context().trim().to_string())
                .as_str();
            let ctx_score = if !ctx_trimmed.is_empty() && lm.knows_word(entry.word).is_some() {
                f64::from(self.word_lm_context_score(ctx_trimmed, entry.word))
            } else {
                0.0
            };
            // 若带上下文且开启 NNLM 重排，复用已缓存的上下文与首候选分计算相对语境分；
            // 否则以候选末位为基准加 boost，避免低频落榜词无语境倒挂反超原前排高频词。
            let score = if nnlm_enabled && !ctx_trimmed.is_empty() && top_score.is_finite() {
                if let Some(model) = &nnlm_model {
                    let pair = nnlm_ctx_top.get_or_insert_with(|| {
                        let top_w = top_text.as_deref()?;
                        let toks = model.context_tokens(ctx_trimmed);
                        let top_s = f64::from(model.score_many(&toks, &[top_w])[0]);
                        Some((toks, top_s))
                    });
                    if let Some((ctx_toks, top_s)) = pair.as_ref() {
                        let entry_s = f64::from(model.score_many(ctx_toks, &[entry.word])[0]);
                        let nnlm_delta = (entry_s - *top_s).clamp(-8.0, 8.0);
                        top_score - 1.5
                            + entry.boost * 0.5
                            + nnlm_delta
                            + 1.5 * ctx_score.max(0.0)
                            + 3.0 * hist_hot
                    } else {
                        floor_score - 0.1 + entry.boost + 1.5 * ctx_score.max(0.0) + 3.0 * hist_hot
                    }
                } else {
                    floor_score - 0.1 + entry.boost + 1.5 * ctx_score.max(0.0) + 3.0 * hist_hot
                }
            } else {
                floor_score - 0.1 + entry.boost + 1.5 * ctx_score.max(0.0) + 3.0 * hist_hot
            };
            candidates.push(Candidate {
                text: entry.word.to_string(),
                pinyin: jp_pinyin.clone(),
                score,
                features: Feature {
                    coverage_score: 1.0,
                    full_jianpin: 1.0,
                    history_use_count: hist_heat as f32,
                    history_hot_val: hist_hot as f32,
                    with_context: if ctx_trimmed.is_empty() { 0.0 } else { 1.0 },
                    context_bigram_score: ctx_score as f32,
                    ..Feature::default()
                },
                words: vec![CandidateWord {
                    text: entry.word.to_string(),
                    pinyin: entry.pinyin.to_string(),
                    freq: real_freq,
                    known: true,
                }],
                consumed: normalized.len(),
            });
            changed = true;
        }
        if changed {
            candidates.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
        }
    }

    /// 将当前输入键下用户明确点选过的简拼/混拼/补全/T9 候选提升至前排（词放第 1，单字遵守次位保护）。
    /// 若该词因词频偏低未挤进前 N 候选，直接从词库精准召回并插入，确保「学一次就记住」。
    fn promote_key_picks(&self, raw_key: &str, at_ms: u64, candidates: &mut Vec<Candidate>) {
        let Some(key) = learn::normalize_pick_key(raw_key) else {
            return;
        };
        if key.len() < 2 {
            return;
        }
        let picks = self
            .key_picks
            .read()
            .ok()
            .map(|kp| kp.words_for_key(&key, at_ms))
            .unwrap_or_default();
        if picks.is_empty() {
            return;
        }
        let rb_penalty = |word: &str| -> f64 {
            self.rollbacks
                .read()
                .ok()
                .and_then(|rb| rb.get(word).copied())
                .map(|e| learn::decayed(e, at_ms))
                .unwrap_or(0.0)
        };
        // 选取扣除回滚惩罚后有效热度最高的多字词置顶
        let mut best_word: Option<(String, f64)> = None;
        for (word, heat) in &picks {
            if word.chars().count() <= 1 {
                continue;
            }
            let eff = (*heat - 0.85 * rb_penalty(word)).max(0.0);
            if eff < learn::MIN_PICK_HEAT {
                continue;
            }
            if best_word.as_ref().is_none_or(|(_, bh)| eff > *bh) {
                best_word = Some((word.clone(), eff));
            }
        }
        let Some((target_word, target_eff)) = best_word else {
            return;
        };
        // 同维度比较：原首位是否也在「同一个 key」下被用户点选过（扣除回滚分），避免全局词频误压简拼置顶
        let first_key_eff = candidates
            .first()
            .filter(|c| !is_raw_candidate(c))
            .map(|first| {
                let first_heat = picks
                    .iter()
                    .find(|(w, _)| w == &first.text)
                    .map_or(0.0, |(_, h)| *h);
                (first_heat - 0.85 * rb_penalty(&first.text)).max(0.0)
            })
            .unwrap_or(0.0);
        // 若已在候选里直接提至首位（仅当原首位在同一 key 下热度不高于目标词）
        if let Some(pos) = candidates
            .iter()
            .position(|c| !is_raw_candidate(c) && c.text == target_word)
        {
            if pos > 0 && first_key_eff < target_eff {
                let c = candidates.remove(pos);
                candidates.insert(0, c);
                make_scores_monotonic(candidates);
            }
            return;
        }
        // 未进入当前前 N 候选（如 xzy -> 先这样）：同准入规则，从词库精准召回后插到首位
        if first_key_eff < target_eff {
            if let Some(mut synth) = self.synthesize_key_pick_candidate(&key, &target_word, at_ms) {
                if let Some(first) = candidates.first() {
                    synth.score = first.score + 0.5;
                }
                candidates.insert(0, synth);
                candidates.truncate(self.config().max_candidates.max(1));
                make_scores_monotonic(candidates);
            }
        }
    }

    fn synthesize_key_pick_candidate(
        &self,
        key: &str,
        word: &str,
        at_ms: u64,
    ) -> Option<Candidate> {
        let cfg = self.config();
        let is_t9 = key.bytes().all(|b| matches!(b, b'2'..=b'9'));
        let mut found_py: Option<(String, f64)> = None;
        if let Some((py, freq)) = self.lexicon.entry(word) {
            if (is_t9 && t9_matches_pinyin(key, &py))
                || (!is_t9 && raw_matches_pinyin_abbrev(key, &py))
                || (cfg.shuangpin
                    && crate::shuangpin::decode(cfg.shuangpin_scheme, key)
                        .iter()
                        .any(|d| raw_matches_pinyin_abbrev(&d.pinyin.replace('\'', ""), &py)))
            {
                found_py = Some((py, freq));
            }
        }
        if found_py.is_none()
            && !is_t9
            && key.bytes().all(|b| b.is_ascii_lowercase())
            && key.len() == word.chars().count()
        {
            let queries: Vec<SyllableQuery> = key
                .bytes()
                .map(|b| SyllableQuery::Jianpin { letter: b })
                .collect();
            for e in self.lexicon.lookup_common(&queries) {
                if e.word == word {
                    let py = e
                        .keys
                        .iter()
                        .filter_map(|k| crate::syllable::Syllable::from_id(k.id).map(|s| s.text))
                        .collect::<Vec<_>>()
                        .join(" ");
                    found_py = Some((py, e.freq));
                    break;
                }
            }
        }
        let (py, freq) = found_py?;
        let heat = self.history_heat(word, at_ms) as f32;
        let joined_py: String = py.split_whitespace().collect::<String>().to_ascii_lowercase();
        let is_prefix_only = !is_t9 && joined_py.starts_with(key) && joined_py.len() > key.len();
        let is_pure_jp = !is_t9 && !is_prefix_only && key.len() == word.chars().count();
        Some(Candidate {
            text: word.to_string(),
            pinyin: py.clone(),
            score: 0.0,
            features: Feature {
                coverage_score: 1.0,
                full_jianpin: if is_pure_jp { 1.0 } else { 0.0 },
                prefix_completion: if is_prefix_only {
                    (joined_py.len() - key.len()).min(3) as f32
                } else {
                    0.0
                },
                history_use_count: heat,
                history_hot_val: (1.0 + heat).ln(),
                ..Feature::default()
            },
            words: vec![CandidateWord {
                text: word.to_string(),
                pinyin: py,
                freq,
                known: true,
            }],
            consumed: key.len(),
        })
    }

    /// 应用持久化退格改选纠偏（`c` 行）：在 `apply_traditional` 之前执行，直接比对词库形态；
    /// 仅对多字词生效（自动忽略旧版遗留的单字 `c` 行，防止同音单字如「的/得/地」被永久劫持首位）；
    /// 仅当正向净热度 `heat(wrong -> right) > heat(right -> wrong)` 且 `wrong` 净选词热度未明显反超 `right` 时提至错词之前。
    fn apply_persistent_corrections(&self, at_ms: u64, candidates: &mut Vec<Candidate>) {
        if candidates.len() < 2 {
            return;
        }
        let Ok(corr) = self.corrections.read() else {
            return;
        };
        let mut moved = false;
        let mut i = 0;
        let mut guard = 0;
        while i < candidates.len().min(10) && guard < 24 {
            if is_raw_candidate(&candidates[i]) {
                i += 1;
                continue;
            }
            let wrong = candidates[i].text.as_str();
            if wrong.chars().count() < 2 || !corr.has_wrong(wrong) {
                i += 1;
                continue;
            }
            let wrong_eff = effective_pick_heat(&candidates[i]);
            let mut best_right: Option<(usize, f64)> = None;
            for j in (i + 1)..candidates.len() {
                if is_raw_candidate(&candidates[j]) {
                    continue;
                }
                let right = candidates[j].text.as_str();
                if right.chars().count() < 2 {
                    continue;
                }
                let right_eff = effective_pick_heat(&candidates[j]);
                if wrong_eff > right_eff + 1.0 {
                    continue;
                }
                let fwd = corr.heat(wrong, right, at_ms);
                let rev = corr.heat(right, wrong, at_ms);
                if fwd >= learn::MIN_PICK_HEAT
                    && fwd > rev
                    && best_right.is_none_or(|(_, bh)| fwd - rev > bh)
                {
                    best_right = Some((j, fwd - rev));
                }
            }
            if let Some((j, _)) = best_right {
                let right_cand = candidates.remove(j);
                candidates.insert(i, right_cand);
                moved = true;
                guard += 1;
                // 保持 i 不前进，继续检查链式纠偏 A -> B -> C
                continue;
            }
            i += 1;
        }
        if moved {
            make_scores_monotonic(candidates);
        }
    }
}

/// 输入正好是一个完整音节（xian、ji、zhe）时：本音节的字排在补全出来的字（想、就、真）前面，
/// 纠错出来的（gei → 被、飞；si → 是，漏按 h）再往后。
///
/// 补全每个字母只罚 1.4 左右，高频字补全以后常常比本音节的字分还高；已经打全的音节，
/// 用户要的是这个音节的字。多音节输入、没打全的音节不动。
fn exact_syllable_first(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let exact = |c: &Candidate| c.features.typo_count == 0.0 && c.features.prefix_completion == 0.0;
    let one_syllable = candidates
        .iter()
        .any(|c| exact(c) && c.words.len() == 1 && c.words[0].known && !c.pinyin.contains(' '));
    if !one_syllable {
        return candidates;
    }
    let (mut out, rest): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(exact);
    lift_split_word(&mut out);
    // 补全的在前、纠错的在后，各自按分数
    let (completions, typos): (Vec<Candidate>, Vec<Candidate>) =
        rest.into_iter().partition(|c| c.features.typo_count == 0.0);
    // 分数也压到前面的下面，后面按分数合并、排序的地方不会再把它们换上来
    for c in completions.into_iter().chain(typos) {
        let floor = out.last().map_or(0.0, |last| last.score);
        out.push(Candidate {
            score: c.score.min(floor - 1e-3),
            ..c
        });
    }
    out
}

/// 一个音节也能切成两个音节的整词（xian → 西安）：分数和第一名差得不多时，至少排到第 [`SPLIT_WORD_SLOT`] 位。
/// 单字太多，按分数它常常排在十几位以后，第一页看不到。
fn lift_split_word(exact: &mut Vec<Candidate>) {
    let Some(top) = exact.first().map(|c| c.score) else {
        return;
    };
    let found = exact.iter().position(|c| {
        c.words.len() == 1 && c.pinyin.contains(' ') && top - c.score <= SPLIT_WORD_MARGIN
    });
    let Some(at) = found.filter(|&at| at > SPLIT_WORD_SLOT) else {
        return;
    };
    let mut word = exact.remove(at);
    // 分数夹在前后两个之间，后面再按分数排也不会变
    let (above, below) = (exact[SPLIT_WORD_SLOT - 1].score, exact[SPLIT_WORD_SLOT].score);
    word.score = (above + below) / 2.0;
    exact.insert(SPLIT_WORD_SLOT, word);
}

/// [`lift_split_word`]：最多和第一名差多少（自然对数）。实测 xian 的「西安」差 3.0，
/// 别的音节能切出来的整词（提案、彼岸、立案、堤岸）差 4 以上，不抬。
const SPLIT_WORD_MARGIN: f64 = 3.5;
/// [`lift_split_word`]：抬到第几位（从 0 数，4 是第五个）。
const SPLIT_WORD_SLOT: usize = 4;

/// 第 k 个字母之后在原始串里的字节位置（跳过紧随其后的隔音符）。
fn letters_to_bytes(raw: &str, letters: usize) -> usize {
    let bytes = raw.as_bytes();
    let mut seen = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() && seen < letters {
        if bytes[idx].is_ascii_alphabetic() {
            seen += 1;
        }
        idx += 1;
    }
    while idx < bytes.len() && bytes[idx] == b'\'' {
        idx += 1;
    }
    idx
}

/// 把句首词候选并入整句候选。
///
/// 整句是一个词时（shijie -> 世界）句首词放在最后；整句由多个词拼成时
/// （长句）第二名往后的整句只是小改动，价值不如句首词，所以句首词紧跟第一名。
/// 词频低于这个数的词不受「精确优先」保护（rime-ice 里约排在 20 万名以后，多是生僻或凑出来的条目）。
const EXACT_PROTECT_MIN_FREQ: f64 = 1000.0;
/// 整个输入是一个词、音节数到这个数时，「精确优先」不看词频，几个词拼出来的候选也排它后面。
const EXACT_LONG_SYLLABLES: usize = 3;
/// 上面这条规则要的最低词频：只有个位数词频的条目（赤锦腕 1、大李窑 3）多是人名地名，
/// 撞上常用词拼出来的整句（吃 | 今晚、搭理 | 要）时不该抢第一；它们照样在第一页的同音词里。
/// 占位词频是 100，手工补的冷门词（发一版 65）也在这条线以上。
const EXACT_LONG_MIN_FREQ: f64 = 10.0;
/// 没有上文时，输入至少这么多个音节才用字级神经语言模型重排（有上文时都用）。
/// scripts/eval.sh 实测（WowType 自己的 nnlm.bin，权重 0.5）：门槛 0 时日常整句 +2.2、上文 +4.9，
/// 但常用词 -3.5、简拼 -6.7、截断 -8.7；门槛 4 时冷门词还掉 1.6；门槛 5 时单独打词的各组和不带模型时一样，
/// 日常整句 90.6% -> 94.2%、上文 89.1% -> 94.0%。
const NNLM_MIN_SYLLABLES: usize = 5;
/// 神经语言模型特征最低到多少（自然对数），免得一条特别离谱的把分数拉得太开。
const NNLM_FLOOR: f64 = 20.0;
/// 一次重排最多让神经语言模型算多少个字（几条路径按公共前缀合并后数），给每键的开销定个上限（约 0.1 ms 一个字）。
/// 实测日常整句逐键打（tools/eval/daily.tsv 的 138 句、3114 键）一次最多 59 个字、平均 20 个，
/// 上限 24 时排序评测也一样；只有特别长、几条路径又各说各的输入会被截。
const NNLM_MAX_CHARS: usize = 64;

/// [`Engine::nnlm_scores`] 要让模型打分的路径：按束搜索分数从高到低最多 `limit` 条，
/// 要算的字数（几条路径按公共前缀合并后数，同一前缀模型只算一次）到 [`NNLM_MAX_CHARS`] 为止，
/// 至少两条才有得比。返回的是 `order` 的前几个。
fn nnlm_picks(paths: &[BeamPath], order: &[usize], limit: usize) -> Vec<usize> {
    let mut picked: Vec<usize> = Vec::with_capacity(limit);
    let mut texts: Vec<Vec<char>> = Vec::with_capacity(limit);
    let mut chars = 0usize;
    for &i in order.iter().take(limit) {
        let text: Vec<char> = paths[i].text.chars().collect();
        let shared = texts
            .iter()
            .map(|t| t.iter().zip(&text).take_while(|(a, b)| a == b).count())
            .max()
            .unwrap_or(0);
        let cost = text.len() - shared;
        if picked.len() >= 2 && chars + cost > NNLM_MAX_CHARS {
            break;
        }
        chars += cost;
        picked.push(i);
        texts.push(text);
    }
    picked
}

/// 这条路径是不是「照着打的字母读」：每个词词库里都有，只打了声母、补全出来的音节只在最后一个词里
/// （还没打完的那个音节）。是的话返回它纠了几处错，不是返回 None。
///
/// 中间夹着只打了声母的音节的（zh r ge、shen m r）不算：那多半是按错键以后硬解出来的。
fn typed_reading_typos(path: &BeamPath) -> Option<usize> {
    let (last, head) = path.words.split_last()?;
    let solid = |w: &BeamWord| w.known && !w.text.is_empty();
    if !head
        .iter()
        .all(|w| solid(w) && w.abbrev == 0 && w.completion == 0 && !w.jianpin)
    {
        return None;
    }
    if !solid(last) || last.abbrev > 1 || (last.abbrev == 1 && !last.ends_abbrev) {
        return None;
    }
    Some(path.typos)
}

/// 纠错多的候选不能排到纠错少的「照着打的字母读」的候选前面。
///
/// 最常见的是一处都不用纠：`cehaohou` 每个音节都打对了，就该出「测好后」；把 c 当成按错的 d
/// 得到的「的好后」「得好后」只能排在后面。纠错的罚分是固定的，「的」「得」这种字的词频、
/// 神经语言模型给的分却可以高出很多，光靠分数拦不住（接着「我本地」打 `cehao` 第一个是「的好」，
/// 「测好」和 `ce` 的单字整个不见了）。所以这里不比分数，直接按纠错处数压。
///
/// 同理，只需要纠一处就读得通时（`cehaohoi`），纠两处的不能排到它前面。
///
/// 只和音节数不比它多的读法比：`jintiam` 照字母读是 jin | ti | a | m 四个音节，纠一处的
/// 「今天」两个音节就读完了，纠错把输入解释得更省，不压。
/// `typed[i]` 是 [`typed_reading_typos`] 对第 i 条路径的结果。
/// 高置信「两键按反 / 中文习惯序反」放行条件（打破假合法拼音锁死）：
/// 当原读音只是多个未选过的单字硬拼（如 `rugou` -> `如|够`、`mieyou` -> `灭|有`、`souyi` -> `搜|一`），
/// 而 1 处纯对调纠错能得到高频整词（`如果`、`没有`、`所以`）且扣完惩罚后分数仍大幅领先时，允许升首位。
fn is_high_conf_swap_override(cand: &Candidate, typed: &Candidate) -> bool {
    cand.features.swap_only
        && cand.features.typo_count == 1.0
        && cand.words.len() == 1
        && cand.words[0].known
        && cand.words[0].freq >= 150_000.0
        && typed.words.len() >= 2
        && typed.features.history_use_count == 0.0
        && typed.words.iter().all(|w| w.text.chars().count() <= 1)
}

fn typed_reading_first(candidates: &mut [Candidate], typed: &[Option<usize>]) {
    let syllables = |c: &Candidate| c.pinyin.split_whitespace().count();
    // (纠错处数, 音节数) -> (最高分, 是否全部为单字硬拼且未选过)
    let mut readings: Vec<(usize, usize, f64, bool)> = Vec::new();
    for (c, t) in candidates.iter().zip(typed) {
        let Some(typos) = *t else { continue };
        let n = syllables(c);
        let fragmented_single = c.words.len() >= 2
            && c.features.history_use_count == 0.0
            && c.words.iter().all(|w| w.text.chars().count() <= 1);
        match readings.iter_mut().find(|r| r.0 == typos && r.1 == n) {
            Some(r) => {
                if c.score > r.2 {
                    r.2 = c.score;
                    r.3 = fragmented_single;
                }
            }
            None => readings.push((typos, n, c.score, fragmented_single)),
        }
    }
    if readings.is_empty() {
        return;
    }
    for c in candidates.iter_mut() {
        let typos = c.features.typo_count as usize;
        if typos == 0 {
            continue;
        }
        let n = syllables(c);
        let mut best = f64::NEG_INFINITY;
        let mut best_fragmented = false;
        for r in readings.iter().filter(|r| r.0 < typos && r.1 <= n) {
            if r.2 > best {
                best = r.2;
                best_fragmented = r.3;
            }
        }
        if best.is_finite() && c.score >= best {
            let allow_swap_win = best_fragmented
                && c.features.swap_only
                && typos == 1
                && c.words.len() == 1
                && c.words[0].known
                && c.words[0].freq >= 150_000.0
                && c.score >= best + 1.0;
            if !allow_swap_win {
                c.score = best - 1e-3;
            }
        }
    }
}

/// 一条路径里「不实在」的音节数：只打了声母的音节，加上纠错出来的、词库不认识的词的全部音节。
/// [`Engine::nnlm_scores`] 用它跳过乱按出来的长输入。
fn weak_syllables(path: &BeamPath) -> usize {
    path.words
        .iter()
        .map(|w| {
            if w.typos > 0 || !w.known {
                w.pinyin.split_whitespace().count().max(1)
            } else {
                w.abbrev
            }
        })
        .sum()
}

/// 拼音打全了、而且正好是一个实在的词时，这个词必须排第一。
///
/// 补全和纠错的分数里带着词频，高频词补出来以后可能比用户打全了的低频词还高：
/// `zhongdi` 会出「重点」（zhong dian）而不是「种地」，`ka` 出「看」，`beiji` 出「北京」。
/// 用户按空格上屏的是第一个——打到一半时补全排第二只是多按一个键，
/// 打全了却被换成别的词就是打错字。所以排在这个词前面的补全/纠错候选都挪到它后面。
///
/// 同理，整个输入就是一个词时，几个单字硬凑出来的候选（`shidan` 拆成「是 | 但」）
/// 也不该压过它（「实弹」）。
///
/// 「实在的词」：精确匹配（不靠纠错和补全）、要么整个输入是一个词，要么最后一个词
/// 至少两个字（这时只和「前面的词一样、只有最后一个词不同」的候选比）；每个词的词频不低于 [`EXACT_PROTECT_MIN_FREQ`]，或者是用户选过的。
/// 最后是个单字的精确结果（`zhonggu` 拆成「中 | 骨」）不算，用户多半还没打完，
/// 补全照常可以排第一。
fn protect_exact_input(candidates: &mut Vec<Candidate>) {
    let multi = |w: &CandidateWord| w.pinyin.split_whitespace().count() >= 2;
    // 模糊音兜底的词不是照着打的（jiesu 的「结束」是 jie shu）：当了锚点的话下面一个都不挪，
    // 补全出来的「结算」就一直压在打全了的「借宿」前面
    let is_exact = |c: &Candidate| {
        c.features.coverage_score >= 1.0
            && c.features.typo_count == 0.0
            && c.features.prefix_completion == 0.0
            && !c.features.fuzzy
            && !c.words.is_empty()
            && c.words.iter().all(|w| w.known)
    };
    // 三个音节以上、整个输入正好是词库里的一个词：读音这么长还能对上，同音的词库词平均不到两个，
    // 不看词频也算实在的词（前后端、启动器、候选词在 rime-ice 里都只有占位的词频）
    // 切法得是最自然的那种：有个音节更少、够常用的精确整词时（jieran 的「截然」jie ran），
    // 换一种切法才对得上的长词（己二胺 ji er an）不算
    let fewest = fewest_exact_syllables(candidates);
    let long_word = |c: &Candidate| {
        let syllables = c.pinyin.split_whitespace().count();
        c.words.len() == 1
            && c.words[0].freq >= EXACT_LONG_MIN_FREQ
            && syllables >= EXACT_LONG_SYLLABLES
            && fewest.is_none_or(|n| syllables <= n)
    };
    let solid = |c: &Candidate| {
        is_exact(c)
            && (c.words.len() == 1 || c.words.last().map(multi).unwrap_or(false))
            && (c.features.history_count > 0.0
                || long_word(c)
                || c.words.iter().all(|w| w.freq >= EXACT_PROTECT_MIN_FREQ))
    };
    // 长的整词先提到拼出来的整句前面：fayiban 里 法 | 一般 本身也算「实在的」（最后一个词两个字），
    // 下面按第一个实在的候选当锚点时轮不到「发一版」。用户选过的整句不动
    // 只压过读音完全一样的拼凑（启动 | 其 = qi dong qi）；分数只抬到刚好高过它，后面的不动
    // （整段压成等差会让 compose_candidates 按分差去掉硬凑整句的判断失效）
    if let Some(word_at) = candidates.iter().position(|c| is_exact(c) && long_word(c)) {
        let stitched = candidates[..word_at].iter().position(|c| {
            c.words.len() >= 2
                && c.features.history_use_count == 0.0
                && same_syllables(c, &candidates[word_at])
        });
        if let Some(at) = stitched {
            let mut word = candidates.remove(word_at);
            word.score = word.score.max(candidates[at].score + 1e-3);
            candidates.insert(at, word);
            for i in 1..candidates.len() {
                if candidates[i].score > candidates[i - 1].score {
                    candidates[i].score = candidates[i - 1].score - 1e-3;
                }
            }
        }
    }
    let Some(anchor) = candidates.iter().position(solid) else {
        return;
    };
    if anchor == 0 {
        return;
    }
    let whole_word = candidates[anchor].words.len() == 1;
    let long_anchor = long_word(&candidates[anchor]);
    let anchor_pinyin = candidates[anchor].pinyin.clone();
    // 精确结果是几个词拼的（我在 | 种地）时，只管开头一样、只是后面换了词的拼凑结果
    // （我 | 在重点）；一个整词盖住全部输入的（从善如流 vs 从善 | 入理）是更强的证据，不动
    let head_text: String = {
        let words = &candidates[anchor].words;
        words[..words.len() - 1]
            .iter()
            .map(|w| w.text.as_str())
            .collect()
    };
    let same_head =
        |c: &Candidate| whole_word || (c.words.len() >= 2 && c.text.starts_with(&head_text));
    let yields = |c: &Candidate| {
        let corrected = c.features.typo_count > 0.0 || c.features.prefix_completion > 0.0;
        // 长的整词前面，几个词拼出来的都让位（启动 | 其、前后 | 断）；短的整词只压过全是单字拼的
        (corrected && same_head(c))
            || (whole_word
                && c.words.len() >= 2
                && ((long_anchor && c.pinyin.split_whitespace().eq(anchor_pinyin.split_whitespace()))
                    || !c.words.iter().any(multi)))
    };
    if !candidates[..anchor].iter().any(yields) {
        return;
    }
    let mut ahead = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < anchor && yields(&c) {
            ahead.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = keep
        .iter()
        .position(solid)
        .map(|i| i + 1)
        .unwrap_or(keep.len());
    keep.splice(at..at, ahead);
    // 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变
    for i in 1..keep.len() {
        if keep[i].score >= keep[i - 1].score {
            keep[i].score = keep[i - 1].score - 1e-3;
        }
    }
    *candidates = keep;
}

/// 纠错出来的候选不排在第一个照着打的读法（不纠错、每个词词库里都有、不是简拼、不是模糊音兜底）前面，
/// 除非它用的音节更少（`jintiam` 的「今天」）。用户的原话：纠错应该是「添加可疑的候选词，而不是替代原候选词」。
///
/// 模糊音兜底的词不在这里管：`penyou` 出「朋友」、`shengme` 出「什么」排第一是回归集定死的。
///
/// [`typed_reading_first`] 在束搜索的结果上按分数压过一次，但后面按位置挪候选的步骤会把它绕过去：
/// `sheihaiyo` 里压纠错词「谁还要」用的基准是补全出来的「谁还有」（yo → you），[`protect_exact_input`]
/// 接着把补全的整句挪到「谁嗨哟」后面，「谁还要」就又成了第一个。这里按位置再拦一次，
/// 不管前面谁动过顺序。只挪第一个照着打的读法前面的。
fn typos_after_typed(candidates: &mut Vec<Candidate>) {
    if yield_to_typed(candidates, is_typed_reading, |c| c.features.typo_count > 0.0) {
        make_scores_monotonic(candidates);
    }
}

/// 纠错的候选（`correction`）让到照着打的读法（`typed`）后面，返回有没有挪动。[`typos_after_typed`]、
/// [`settle_corrections`] 共用。
///
/// 一个纠错候选要让位，当且仅当列表里有一个音节数不比它多的照着打的读法、而它排在所有这样的读法前面；
/// 让到第一个这样的读法后面。以前只和**第一个**照着打的读法比音节数：`chaikaibaozhua` 排在前面的照着打的读法是
/// 五个音节的「拆开抱住啊」（bao zhu a），四个音节的纠错词「拆开爆炸」（zhua 当成 zha）就算「音节更少」不用让，
/// 可是照着打本来也能读成四个音节（bao zhua），只是那条读法排在后面。
/// 音节确实更少的（`jintiam` 的「今天」两个音节，照着打至少三个）照旧不让。
fn yield_to_typed(
    candidates: &mut Vec<Candidate>,
    typed: impl Fn(&Candidate) -> bool,
    correction: impl Fn(&Candidate) -> bool,
) -> bool {
    let syllables = |c: &Candidate| c.pinyin.split_whitespace().count();
    let Some(fewest) = candidates.iter().filter(|c| typed(c)).map(syllables).min() else {
        return false;
    };
    let best_typed = candidates
        .iter()
        .filter(|c| typed(c) && syllables(c) == fewest)
        .max_by(|a, b| a.score.total_cmp(&b.score));
    let exempt_swap = |c: &Candidate| -> bool {
        best_typed.is_some_and(|t| is_high_conf_swap_override(c, t) && c.score >= t.score + 1.0)
    };
    // 到目前为止见过的照着打的读法里最少的音节数
    let mut seen = usize::MAX;
    let needs_move = candidates.iter().any(|c| {
        if typed(c) {
            seen = seen.min(syllables(c));
            false
        } else {
            correction(c) && !exempt_swap(c) && syllables(c) >= fewest && syllables(c) < seen
        }
    });
    if !needs_move {
        return false;
    }
    let mut out: Vec<Candidate> = Vec::with_capacity(candidates.len());
    let mut held: Vec<Candidate> = Vec::new();
    let mut seen = usize::MAX;
    let best_typed_clone = best_typed.cloned();
    for c in candidates.drain(..) {
        if typed(&c) {
            let n = syllables(&c);
            seen = seen.min(n);
            out.push(c);
            // 这个读法的音节不比它们多：等它的纠错候选接在它后面，先后不变
            let (release, keep): (Vec<Candidate>, Vec<Candidate>) =
                held.into_iter().partition(|h| syllables(h) >= n);
            out.extend(release);
            held = keep;
        } else if correction(&c)
            && !best_typed_clone
                .as_ref()
                .is_some_and(|t| is_high_conf_swap_override(&c, t) && c.score >= t.score + 1.0)
            && syllables(&c) >= fewest
            && syllables(&c) < seen
        {
            held.push(c);
        } else {
            out.push(c);
        }
    }
    out.extend(held);
    *candidates = out;
    true
}

/// 「照着打的读法」：不纠错、不是简拼、不是模糊音兜底，每个词词库里都有。末音节补全出来的也算
/// （`nish` 的「你说」：字母一个没改，只是还没打完）。[`typos_after_typed`]、[`settle_corrections`] 用同一个定义。
fn is_typed_reading(c: &Candidate) -> bool {
    !is_raw_candidate(c)
        && c.features.typo_count == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
        && !c.words.is_empty()
        && c.words.iter().all(|w| w.known)
}

/// 照着打的读法读得通时，纠错出来的候选最多这么多个能排在照着打的候选前面，见 [`settle_corrections`]。
/// librime 的做法是一次最多出 4 个纠错候选（`max_corrections_`）。
const TYPO_QUOTA: usize = 3;

/// 整条管线的最后一步：纠错是「添加可疑的候选」，有名额，不许成片排在正常候选前面。
///
/// 1. 输入照着字母读得通时（有一个用完整个输入的照着打的读法，见 [`is_typed_reading`]），纠错的候选不排在
///    第一个照着打的读法前面，除非它用的音节更少（`jintiam` 的「今天」）。[`typos_after_typed`] 在拼句首词之前
///    拦过一次；这里是最后一步，后面再没有按位置挪候选的步骤能把它冲掉。
/// 2. 排第一的不是纠错出来的时，纠错的候选只留最前面的 [`TYPO_QUOTA`] 个在原来的位置，其余的挪到整个列表的
///    最后面（不删：纠错只「加」）。以前整句、整词的纠错结果成片接在第一页的句首词后面：`nishi` 第 12 到 36 个
///    全是 n 当成 j、b、m 纠出来的「即使、笔试、迷失……」，ni 剩下的单字、换切法的词都被压到第五页以后。
///    第一名读得通（全拼、补全、简拼都算：`mhw` 的「美猴王」）时，按错键的可能性本来就小，值得一看的只有最好的那几个。
///
/// 排第一的本身就是纠错出来的（`zhognguo`、`nihoa` 本来就读不通，`jintiam` 纠了以后音节更少）时不限名额：
/// 这时纠错的就是正经候选。用户选过的纠错词不占名额也不挪。`total` 是整个输入的字节数。
fn settle_corrections(candidates: &mut Vec<Candidate>, total: usize) {
    let correction = |c: &Candidate| !is_raw_candidate(c) && c.features.typo_count > 0.0;
    let picked = |c: &Candidate| c.features.history_use_count > 0.0;
    if !candidates.iter().any(correction) {
        return;
    }

    // 1. 让位：音节不比照着打的读法少的纠错候选，不排在那个读法前面
    let mut changed = yield_to_typed(
        candidates,
        |c| c.consumed >= total && is_typed_reading(c),
        |c| c.consumed >= total && correction(c),
    );

    // 2. 名额：第一名不是纠错的时，排在正常候选前面的纠错候选最多 TYPO_QUOTA 个
    let top_corrected = candidates
        .iter()
        .find(|c| !is_raw_candidate(c))
        .is_some_and(correction);
    let last_normal = candidates
        .iter()
        .rposition(|c| !is_raw_candidate(c) && !correction(c));
    if let (false, Some(last_normal)) = (top_corrected, last_normal) {
        let counted = |c: &Candidate| correction(c) && !picked(c);
        if candidates[..last_normal].iter().filter(|c| counted(c)).count() > TYPO_QUOTA {
            let mut keep = Vec::with_capacity(candidates.len());
            let mut rest = Vec::new();
            let mut kept = 0usize;
            for (i, c) in candidates.drain(..).enumerate() {
                if i < last_normal && counted(&c) {
                    kept += 1;
                    if kept > TYPO_QUOTA {
                        rest.push(c);
                        continue;
                    }
                }
                keep.push(c);
            }
            // 接在最后一个正常候选后面（原来就在最后的纠错候选之前），先后不变
            let at = keep
                .iter()
                .rposition(|c| !is_raw_candidate(c) && !correction(c))
                .map_or(keep.len(), |i| i + 1);
            keep.splice(at..at, rest);
            *candidates = keep;
            changed = true;
        }
    }
    if changed {
        make_scores_monotonic(candidates);
    }
}

/// 照着打、打全了、整个输入正好是词库里一个够常用的词（[`EXACT_PROTECT_MIN_FREQ`]）。
fn is_exact_frequent_word(c: &Candidate) -> bool {
    c.words.len() == 1
        && c.words[0].known
        && c.words[0].freq >= EXACT_PROTECT_MIN_FREQ
        && c.features.coverage_score >= 1.0
        && c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
}

/// 整句精确全拼保护：>=5 个合法全拼音节、全部为词库已知词、末尾词为多字词或高频虚词/单字，
/// 且无纠错/无模糊/无补全/无全简拼。
/// 防止长句末尾合法音节（如 `...qitale` 的 `le`）被前缀补全（`le -> lei` -> `其他类`）抢占首位，
/// 同时不误伤合法未打全长句（如 `womenyiqiquchifa` 末尾低频单字「发」不应压过补全「吃饭」）。
fn is_exact_full_sentence(c: &Candidate) -> bool {
    let last_word_solid = c
        .words
        .last()
        .is_some_and(|w| w.text.chars().count() >= 2 || w.freq >= 500_000.0);
    last_word_solid
        && c.words.len() >= 2
        && c.words.iter().all(|w| w.known)
        && c.features.coverage_score >= 1.0
        && c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
        && {
            let mut syl_count = 0usize;
            for tok in c.pinyin.split_whitespace() {
                if !crate::syllable::is_valid(tok) {
                    return false;
                }
                syl_count += 1;
            }
            syl_count >= 5
        }
}

/// 照着打的读法本身就是词库里一个够常用的词时，模糊音兜底的词排在第一个这样的词后面
/// （`penyou`：喷油、朋友；`zuijing`：最精、最近）。
///
/// 照着打只能几个字硬凑（`shengme` 没有 sheng me 这个词）时不动，模糊音的词照旧排第一（什么）：
/// 那时它多半才是用户要的。用户选过的模糊音词也不动。
fn fuzzy_after_exact_word(candidates: &mut Vec<Candidate>) {
    let Some(first) = candidates.iter().position(is_exact_frequent_word) else {
        return;
    };
    let yields = |c: &Candidate| c.features.fuzzy && c.features.history_use_count == 0.0;
    if !candidates[..first].iter().any(yields) {
        return;
    }
    let mut moved = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < first && yields(&c) {
            moved.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = keep.iter().position(is_exact_frequent_word).map_or(keep.len(), |i| i + 1);
    keep.splice(at..at, moved);
    make_scores_monotonic(&mut keep);
    *candidates = keep;
}

/// 打全了、整个输入正好是一个够常用的词（[`EXACT_PROTECT_MIN_FREQ`]）或完整全拼长句时，
/// 补全出来的候选都排在这些精确候选后面。
///
/// [`protect_exact_input`] 只认第一个这样的词：它已经排第一时什么都不挪。`fangxiangji` 第一个是「放像机」，
/// 补全的「方向键」（jian）就一直压在同样打全了的「芳香剂」前面。补全只能「加」候选，不能抢打全了的词或长句的位置。
/// 用户选过的补全不挪。
fn completions_after_exact_words(candidates: &mut Vec<Candidate>) {
    let has_exact_word = candidates.iter().any(is_exact_frequent_word);
    let is_exact: fn(&Candidate) -> bool = if has_exact_word {
        is_exact_frequent_word
    } else {
        is_exact_full_sentence
    };
    // 整词保护按 rposition 保护所有同音整词；整句保护按 position 只让位于首条高质量精确整句，避免压过未打全长句
    let anchor = if has_exact_word {
        candidates.iter().rposition(is_exact)
    } else {
        candidates.iter().position(is_exact)
    };
    let Some(last) = anchor else {
        return;
    };
    let yields = |c: &Candidate| c.features.prefix_completion > 0.0 && c.features.history_use_count == 0.0;
    if !candidates[..last].iter().any(yields) {
        return;
    }
    let mut moved = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < last && yields(&c) {
            moved.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = if has_exact_word {
        keep.iter().rposition(is_exact).map_or(keep.len(), |i| i + 1)
    } else {
        keep.iter().position(is_exact).map_or(keep.len(), |i| i + 1)
    };
    keep.splice(at..at, moved);
    make_scores_monotonic(&mut keep);
    *candidates = keep;
}

/// 两个候选的音节一样（整词和拼凑出来的整句：启动器 / 启动 | 其）。
fn same_syllables(a: &Candidate, b: &Candidate) -> bool {
    a.pinyin.split_whitespace().eq(b.pinyin.split_whitespace())
}

/// 不靠纠错、补全、整个输入是一个够常用（[`EXACT_PROTECT_MIN_FREQ`]）的词库词的候选里，最少几个音节。
fn fewest_exact_syllables(candidates: &[Candidate]) -> Option<usize> {
    candidates
        .iter()
        .filter(|c| {
            c.words.len() == 1
                && c.words[0].known
                && c.words[0].freq >= EXACT_PROTECT_MIN_FREQ
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.features.coverage_score >= 1.0
        })
        .map(|c| c.pinyin.split_whitespace().count())
        .min()
}

/// 用户在设置里加的自定义词排最前（语言模型不认识它们，光靠词频排不上来）。
///
/// 纠错读出来的不提（#269）：导入的自定义词里常有词库本来就有的常用词（ji shi 及时），
/// 打 `nishi` 时 n 当成按错的 j 读出「及时」，以前也被提到第一，把照着打的「你是」顶下去了。
/// 纠错只能加候选，不能盖过照着打的（docs/ENGINE-INVARIANTS.md）。
impl Engine {
    fn promote_custom(&self, candidates: &mut [Candidate]) {
        let custom = |c: &Candidate| {
            c.words.len() == 1 && c.features.typo_count == 0.0 && self.lexicon.is_custom(&c.text)
        };
        if candidates.iter().any(custom) {
            // 稳定排序：自定义词之间、其余候选之间都保持原来的顺序
            candidates.sort_by_key(|c| !custom(c));
        }
    }

    /// 可选云/端自配 LLM 候选重排：仅当用户主动开启且满足长度与非敏感护栏时执行，
    /// 绝不覆盖自定义词或用户已绑定的键选词，超时即退回本地排序。
    fn apply_cloud_rerank(&self, normalized: &str, at_ms: u64, candidates: &mut Vec<Candidate>) {
        if !self.cloud_rerank_enabled.load(Ordering::Relaxed) || candidates.len() < 2 {
            return;
        }
        let cfg = self.cloud_rerank_config();
        if !cfg.is_active() || normalized.len() < cfg.min_pinyin_len {
            return;
        }
        // 首位已是自定义词或用户显式键选置顶词时不越权覆盖
        if self.lexicon.is_custom(&candidates[0].text) {
            return;
        }
        if let Ok(kp) = self.key_picks.read() {
            if kp
                .words_for_key(normalized, at_ms)
                .iter()
                .any(|(w, _)| w == &candidates[0].text)
            {
                return;
            }
        }
        let mut indices: Vec<usize> = Vec::with_capacity(6);
        let mut texts: Vec<String> = Vec::with_capacity(6);
        for (i, c) in candidates.iter().enumerate() {
            if is_raw_candidate(c) || c.text.is_ascii() {
                continue;
            }
            indices.push(i);
            texts.push(c.text.clone());
            if texts.len() >= 6 {
                break;
            }
        }
        if texts.len() < 2 {
            return;
        }
        let left_ctx = self.context.read().map(|g| g.clone()).unwrap_or_default();
        if let Some(rel) = self
            .cloud_reranker
            .pick_best(&cfg, &left_ctx, normalized, &texts)
        {
            if rel > 0 && rel < indices.len() {
                let target_idx = indices[rel];
                let dest_idx = indices[0];
                let picked = candidates.remove(target_idx);
                candidates.insert(dest_idx, picked);
                make_scores_monotonic(candidates);
            }
        }
    }
}

/// 自定义词的转义：`\n` 换行、`\t` 制表符、`\\` 反斜杠，其余原样。
pub fn unescape_custom(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// 只打一个声母（l、b、zh）时固定排第一的字：词库按读音分的词频把它们排得太后
/// （了 le 348 万，来 1484 万；不 299 万，把 380 万），而且第一个候选不该随上文、选过的字变来变去
/// （#156）。没列的声母照词频排。
const SINGLE_INITIAL_TOP: &[(&str, &str)] = &[
    ("b", "不"),
    ("d", "的"),
    ("g", "个"),
    ("h", "和"),
    ("j", "就"),
    ("l", "了"),
    ("n", "你"),
    ("q", "去"),
    ("r", "人"),
    ("s", "是"),
    ("sh", "是"),
    ("t", "他"),
    ("w", "我"),
    ("y", "一"),
    ("z", "在"),
    ("zh", "这"),
];

/// 输入只是一个声母时，把 [`SINGLE_INITIAL_TOP`] 里的字挪到第一个（在选过最多的字前面；
/// 自定义词、自定义编码之后还会排到它前面）。候选里没有这个字就不动。
///
/// 第一个已经是常选的字（[`promote_picked`] 按 [`strongly_picked`] 提上来的，比如这几天一直在打「赖」）
/// 时不动：首选跟着用户最近的习惯变，不再死钉着「了」（#156）。
fn pin_single_initial(input: &str, candidates: &mut Vec<Candidate>) {
    let Some(&(_, top)) = SINGLE_INITIAL_TOP.iter().find(|(key, _)| *key == input) else {
        return;
    };
    if let Some(i) = candidates
        .iter()
        .position(|c| c.text == top && c.words.len() == 1)
    {
        // 只打一个声母时候选都是简拼出来的（is_picked 不认），这里单独看：最近常选的单字排第一
        let strong = candidates
            .iter()
            .enumerate()
            .filter(|(j, c)| {
                *j != i
                    && c.text.chars().count() == 1
                    && c.features.typo_count == 0.0
                    && c.features.history_use_count >= STRONG_PICK_HEAT
                    && c.features.history_use_count >= 2.0 * candidates[i].features.history_use_count.max(0.5)
            })
            .max_by(|a, b| a.1.features.history_use_count.total_cmp(&b.1.features.history_use_count))
            .map(|(j, _)| j);
        if let Some(j) = strong {
            let c = candidates.remove(j);
            candidates.insert(0, c);
            return;
        }
        let pinned = candidates.remove(i);
        candidates.insert(0, pinned);
    }
}

/// 用户上次给这串输入选过的候选往前放（微信输入法的 FirstUserCandidateRanker /
/// SingleUserWordCanbeSecond）。
///
/// - 词和整句：选得最多的那个放第一（第一个候选被选得更多时不动）。
/// - 单字：第一个候选一般不动——偶尔选一次生僻字，不该让它以后一直顶掉这个音节最常用的字；
///   选过的字按热度从第二位起排（#161：找过一次的字下次就在第一页，不只提选得最多的那一个），
///   最多 [`PICKED_CHARS_MAX`] 个，免得几次手滑把常用字挤到第二页。
///   但最近常选的字（[`strongly_picked`]：选了好几次、比第一个选得多得多）排第一，首选跟着习惯变（#156）；
///   热度按 30 天半衰，不再选了就慢慢退回去，又选回原来的字时更快。
///   两样都有时（xian 选过「西安」也选过「先」）词照样放第一，字跟在后面。
///
/// 只看「这个候选本身被选过」（不算末词命中），而且要精确匹配（不是纠错、补全出来的）。
/// 热度（`history_use_count`，衰减过的）不到 [`learn::MIN_PICK_HEAT`] 的不算：
/// 误选一次的词一个月以后就不再一直顶在前面。
fn promote_picked(candidates: &mut Vec<Candidate>) {
    let single = |c: &Candidate| c.text.chars().count() <= 1;
    let heat = |c: &Candidate| effective_pick_heat(c);
    let mut changed = false;
    // 词和整句：选得最多（扣除回滚惩罚后）的放第一（第一个候选被选得更多时不动）
    let best_word = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| !single(c) && is_picked(c))
        .max_by(|a, b| heat(a.1).total_cmp(&heat(b.1)).then_with(|| b.0.cmp(&a.0)))
        .map(|(i, _)| i);
    if let Some(best) = best_word.filter(|&i| i > 0) {
        // 第一个候选被选得更多（比如常选的单字），就不动它
        if heat(&candidates[0]) < heat(&candidates[best]) {
            let c = candidates.remove(best);
            candidates.insert(0, c);
            changed = true;
        }
    }
    // 单字：第一个候选之后，按热度排选过的字，最多 PICKED_CHARS_MAX 个
    let mut picked: Vec<usize> = (1..candidates.len())
        .filter(|&i| single(&candidates[i]) && is_picked(&candidates[i]))
        .collect();
    // 稳定排序：热度一样时保持原来（按词频）的先后
    picked.sort_by(|&a, &b| heat(&candidates[b]).total_cmp(&heat(&candidates[a])));
    picked.truncate(PICKED_CHARS_MAX);
    if !picked.is_empty() {
        let moved: Vec<Candidate> = picked.iter().map(|&i| candidates[i].clone()).collect();
        let mut rest = Vec::with_capacity(candidates.len());
        for (i, c) in std::mem::take(candidates).into_iter().enumerate() {
            if !picked.contains(&i) {
                rest.push(c);
            }
        }
        let first_strong = rest.first().is_some_and(|first| strongly_picked(&moved[0], first));
        let at = if first_strong { 0 } else { rest.len().min(1) };
        rest.splice(at..at, moved);
        *candidates = rest;
        changed = true;
    }
    if changed {
        make_scores_monotonic(candidates);
    }
}

/// 扣除忽略/退格回滚惩罚后的有效选词热度（与 `hot_val_conf` 统一在线性衰减尺度扣除回滚计数）：
/// 长期被跳过或退格的用户词不再死占首位。
fn effective_pick_heat(c: &Candidate) -> f32 {
    let raw_rollback = c.features.user_word_rollback_score.max(0.0).exp_m1();
    (c.features.history_use_count - 0.85 * raw_rollback).max(0.0)
}

/// [`promote_picked`]：选过的单字最多提前几个。
const PICKED_CHARS_MAX: usize = 3;

/// 一个字选了这么多次（衰减过的热度）以后，才可能顶掉第一个候选（[`strongly_picked`]）。
/// 选个三五次只排第二（#161 找过的字在第一页就行）；连着打一阵子（礼单上全是「赖」）才换首选（#156）。
const STRONG_PICK_HEAT: f32 = 6.0;

/// `picked` 是最近常选的字，该排到 `first` 前面：热度到 [`STRONG_PICK_HEAT`]，而且是 `first` 的两倍以上
/// （`first` 自己也常选时就不换，免得两个字来回跳）。误选一两次不算。
fn strongly_picked(picked: &Candidate, first: &Candidate) -> bool {
    let heat = effective_pick_heat(picked);
    is_picked(picked)
        && heat >= STRONG_PICK_HEAT
        && heat >= 2.0 * effective_pick_heat(first).max(0.5)
}

/// 这个候选本身被精确选过（不是靠末词命中、纠错或补全出来的），而且扣除回滚惩罚后热度够
/// [`learn::MIN_PICK_HEAT`]（误选一次、过了一个月就不算）。
fn is_picked(c: &Candidate) -> bool {
    f64::from(effective_pick_heat(c)) >= learn::MIN_PICK_HEAT
        && c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.full_jianpin == 0.0
}

/// 判断用户原始键串（如 `xzy`、`woxchifan`、`shuruf`）是否匹配某词的空格分隔全拼（全拼、简拼、混简拼或前缀）。
fn raw_matches_pinyin_abbrev(raw: &str, space_pinyin: &str) -> bool {
    let raw = raw.trim().to_ascii_lowercase();
    let syls: Vec<String> = space_pinyin
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if raw.is_empty() || syls.is_empty() {
        return false;
    }
    let joined: String = syls.concat();
    if joined == raw || joined.starts_with(&raw) {
        return true;
    }
    let initials: String = syls
        .iter()
        .filter_map(|s| s.bytes().next())
        .map(char::from)
        .collect();
    if initials == raw {
        return true;
    }
    // 混简拼匹配：每个音节可消耗完整音节、声母或（最后一个音节）非空前缀
    let rb = raw.as_bytes();
    let mut dp = vec![false; rb.len() + 1];
    dp[0] = true;
    for (idx, syl) in syls.iter().enumerate() {
        let sb = syl.as_bytes();
        let mut next = vec![false; rb.len() + 1];
        for pos in 0..rb.len() {
            if !dp[pos] {
                continue;
            }
            if rb[pos] == sb[0] {
                next[pos + 1] = true;
            }
            if rb[pos..].starts_with(sb) {
                next[pos + sb.len()] = true;
            }
            if idx + 1 == syls.len() {
                let rem = &rb[pos..];
                if !rem.is_empty() && sb.starts_with(rem) {
                    next[rb.len()] = true;
                }
            }
        }
        dp = next;
    }
    dp[rb.len()]
}

/// 两个 ASCII 键串的编辑距离（含相邻两键对调）是否不超过 1，用于识别退格后手误重打纠偏。
fn edit_distance_le_1(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab == bb {
        return true;
    }
    let la = ab.len();
    let lb = bb.len();
    if la.abs_diff(lb) > 1 {
        return false;
    }
    if la == lb {
        let mut diffs = Vec::new();
        for i in 0..la {
            if ab[i] != bb[i] {
                diffs.push(i);
                if diffs.len() > 2 {
                    return false;
                }
            }
        }
        return diffs.len() == 1
            || (diffs.len() == 2
                && diffs[0] + 1 == diffs[1]
                && ab[diffs[0]] == bb[diffs[1]]
                && ab[diffs[1]] == bb[diffs[0]]);
    }
    let (short, long) = if la < lb { (ab, bb) } else { (bb, ab) };
    let (mut i, mut j, mut skipped) = (0, 0, false);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if !skipped {
            skipped = true;
            j += 1;
        } else {
            return false;
        }
    }
    true
}

/// 判断 T9 数字串是否匹配空格分隔全拼的全拼数字序列或声母数字序列。
fn t9_matches_pinyin(digits: &str, space_pinyin: &str) -> bool {
    let letter_to_digit = |b: u8| -> Option<u8> {
        match b {
            b'a'..=b'c' => Some(b'2'),
            b'd'..=b'f' => Some(b'3'),
            b'g'..=b'i' => Some(b'4'),
            b'j'..=b'l' => Some(b'5'),
            b'm'..=b'o' => Some(b'6'),
            b'p'..=b's' => Some(b'7'),
            b't'..=b'v' => Some(b'8'),
            b'w'..=b'z' => Some(b'9'),
            _ => None,
        }
    };
    let full_digits: String = space_pinyin
        .bytes()
        .filter_map(|b| letter_to_digit(b.to_ascii_lowercase()))
        .map(char::from)
        .collect();
    if full_digits == digits || full_digits.starts_with(digits) {
        return true;
    }
    let init_digits: String = space_pinyin
        .split_whitespace()
        .filter_map(|s| s.bytes().next().and_then(|b| letter_to_digit(b.to_ascii_lowercase())))
        .map(char::from)
        .collect();
    init_digits == digits
}

/// 长句拆子词时的边界停用字（首尾出现这些常见虚词/单字动词时自动修剪，不把「去星澜阁」当成一个词）。
fn is_subphrase_boundary_stop(c: char) -> bool {
    matches!(
        c,
        '的' | '地' | '得' | '了' | '着' | '过' | '吗' | '呢' | '吧' | '啊' | '呀' | '啦' | '哈'
            | '我' | '你' | '他' | '她' | '它' | '们' | '这' | '那' | '哪' | '个' | '些'
            | '是' | '在' | '有' | '去' | '来' | '到' | '给' | '把' | '被' | '让' | '叫'
            | '和' | '跟' | '与' | '或' | '但' | '而' | '且' | '就' | '才' | '都' | '也'
            | '还' | '再' | '又' | '很' | '太' | '最' | '更' | '真' | '好' | '不' | '没'
    )
}

/// 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变。
fn make_scores_monotonic(candidates: &mut [Candidate]) {
    for i in 1..candidates.len() {
        if candidates[i].score >= candidates[i - 1].score {
            candidates[i].score = candidates[i - 1].score - 1e-3;
        }
    }
}

/// 句首词只在多音节输入里有意义，而且只能在音节边界上切。
///
/// 单音节的 `dan` 不该出「大」（da + 剩个 n），`xian` 不该出「下」：
/// 那是把一个打完的音节拆开了，只会把第一页塞满没用的字。
/// 第一个整句候选是精确全拼时，句首词必须正好用完它的前几个音节；
/// 是简拼或纠错结果时没法对齐字母，只要求它至少两个音节。
///
/// 返回被筛掉、但换一种切法也说得通的词：词本身是完整全拼，剩下的字母也能整个切成
/// 音节（houxuanci 里的「后续」= hou xu | an ci）。它们不该挤进前几页，长尾里补上
/// （位置见 [`Engine::append_more_candidates`]）。
fn prefix_on_syllable_boundaries(
    result: &[Candidate],
    normalized: &str,
    prefix: &mut Vec<Candidate>,
) -> Vec<Candidate> {
    let Some(top) = result
        .iter()
        .find(|c| !is_raw_candidate(c) && !is_mixed_cn_en_candidate(c))
    else {
        prefix.clear();
        return Vec::new();
    };
    // 儿化的音节（wanr）按「音节 + r」两段算：第一名是「玩儿」时，wan 的单字（玩、万）照样是句首词
    let syllables_of = |c: &Candidate| -> Vec<String> {
        c.pinyin
            .split_whitespace()
            .flat_map(|s| match s.strip_suffix('r') {
                Some(base) if !base.is_empty() && s != "er" => {
                    vec![base.to_string(), "r".to_string()]
                }
                _ => vec![s.to_string()],
            })
            .collect()
    };
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let syllables = syllables_of(top);
    // 最后一个音节前面的都和字母对得上：只是末音节补全出来的（daziy 的「打字员」da zi yuan），不是简拼
    let head_aligned = syllables
        .split_last()
        .is_some_and(|(_, head)| letters.starts_with(&head.concat()));
    if syllables.len() >= 2
        && (top.features.full_jianpin > 0.0
            || (syllables.concat().len() > letters.len() + 2 && !head_aligned))
    {
        // 简拼（zgrm）字母和音节对不上，不按边界筛。
        // 以前只看长度：末音节补全出三个以上字母时（y -> yuan、zh -> zhuang）也被当成简拼整个不筛，
        // 纠错出来的句首字（daziy 的「带、代、待」dai）排到 da 的常用字前面，「大」「打」反而被挤掉
        return Vec::new();
    }
    // 第一名是纠错出来的（yusezhi 的「越职」yue zhi、gaj 的「感」gan）时，用户照着打的读法
    // （雨色质 yu se zhi、噶举 ga j…）的音节边界也算：纠错的音节对不上字母，只按它对齐的话
    // 句首词和第一个音节的单字全被筛掉，候选只剩几个纠错出来的整词
    // 第一名是模糊音兜底的词（kaoyang 的「考研」按 kao yang 显示，实际是 kao yan）时也一样：
    // 按它对齐会把照着打的「烤烟…」（kao yan | g）筛掉
    let typed = (top.features.typo_count > 0.0 || top.features.fuzzy)
        .then(|| {
            result.iter().find(|c| {
                !is_raw_candidate(c)
                    && c.features.typo_count == 0.0
                    && c.features.full_jianpin == 0.0
                    && !c.features.fuzzy
                    && c.words.iter().all(|w| w.known)
            })
        })
        .flatten()
        .map(syllables_of)
        // 最后一个音节可以是补全出来的（saj 的「撒娇」sa jiao），比字母长；对齐只看它前面的音节
        .filter(|s| s.len() >= 2);
    let corrected_top = top.features.typo_count > 0.0 || top.features.fuzzy;
    if syllables.len() < 2 && typed.is_none() && !corrected_top {
        prefix.clear();
        return Vec::new();
    }
    // 从头对齐：补全和纠错只改动对不上的那一段，前面对得上的音节边界照样可信
    let mut boundaries = Vec::new();
    for syllables in std::iter::once(&syllables).chain(typed.as_ref()) {
        let mut at = 0;
        for syllable in syllables.iter().take(syllables.len().saturating_sub(1)) {
            if !letters[at..].starts_with(syllable.as_str()) {
                break;
            }
            at += syllable.len();
            if !boundaries.contains(&at) {
                boundaries.push(at);
            }
        }
    }
    let exact = top.features.typo_count == 0.0;
    let mut other_splits = Vec::new();
    // consumed 此时是字母数（音节图里的位置，不含隔音符）
    prefix.retain(|p| {
        let used = p.consumed;
        if exact && p.features.typo_count > 0.0 {
            return false;
        }
        if boundaries.contains(&used) {
            return true;
        }
        let typed_letters = p.pinyin.split_whitespace().collect::<String>() == letters[..used];
        // 第一名是纠错出来的：照着打的字母读出来的句首词一个都不筛（纠错只能「加」候选）。
        // jitnian 的第一名「今天」（jin tian）和字母一个边界都对不上，没有这条时整个候选框只剩「今天」「金田」，
        // ji 的单字全没了；gajg 的「尬」「嘎」、om 的「哦」也是
        if !exact && p.features.typo_count == 0.0 && typed_letters {
            return true;
        }
        if exact && used < letters.len() && typed_letters && splits_into_syllables(&letters[used..]) {
            other_splits.push(p.clone());
        }
        false
    });
    // 整句候选本身的开头（你好中国 -> 你好）最可能是对的，越长越省事，排最前
    let head = |p: &Candidate| top.text.starts_with(&p.text);
    prefix.sort_by_key(|p| std::cmp::Reverse(if head(p) { p.text.chars().count() } else { 0 }));
    // 长的在前（同样长的保持束搜索给的顺序）
    other_splits.sort_by_key(|p| std::cmp::Reverse(p.text.chars().count()));
    other_splits
}

/// 这串字母能不能整个切成合法的全拼音节（an ci、ci）。
///
/// 没有元音的音节（ng、hm、hng，「嗯」「噷」「哼」）不算：linglianjie 切成 li | ng lian jie
/// 没人会这么打，算进去的话 li 的几百个单字都成了「换一种切法」的候选。
fn splits_into_syllables(letters: &str) -> bool {
    let voiced = |s: &str| s.bytes().any(|b| b"aeiouv".contains(&b));
    let mut ok = vec![false; letters.len() + 1];
    ok[0] = true;
    for end in 1..=letters.len() {
        for len in 1..=6.min(end) {
            let syllable = &letters[end - len..end];
            if ok[end - len] && voiced(syllable) && is_valid(syllable) {
                ok[end] = true;
                break;
            }
        }
    }
    ok[letters.len()]
}

/// 双拼读得通时，简拼的词插在双拼候选的第几个后面（见 [`Engine::add_shuangpin_abbrev_words`]）。
///
/// 和下面两个数一起按评测定的（全拼的评测集翻成小鹤、自然码的双拼键，8342 条；jianpin.tsv 翻成双拼简拼）：
/// 插在第 5 个后面、最多 6 个、词频 1000 以上时，双拼打全了的 top1 / top3 / top9 和关掉时一条不差，
/// 简拼的 top9 从 0 到 88%；插在第 1 个后面 top3 少 136 条，插在第 3 个后面、不限个数 top9 少 10 条。
const SHUANGPIN_ABBREV_AFTER: usize = 5;

/// 双拼读得通时最多加几个简拼的词。
const SHUANGPIN_ABBREV_WORDS: usize = 6;

/// 双拼读得通时，最多几个键还试简拼：再长就是打全了的两个音节以上（nihk），简拼的词只是添乱，还要多搜一遍。
/// 读不通时（sm、wmdj）不限。
const SHUANGPIN_ABBREV_MAX_KEYS: usize = 4;

/// 双拼候选用掉的全拼字节数换回双拼键的字节数（一个音节都不到的去掉）。
fn map_shuangpin_consumed(
    result: &mut Vec<Candidate>,
    decoded: &crate::shuangpin::Decoded,
    raw: &str,
    display_len: usize,
    leading: usize,
) {
    result.retain_mut(|c| {
        let used = if is_raw_candidate(c) {
            display_len
        } else {
            decoded.raw_bytes(c.consumed, display_len)
        };
        c.consumed = if used >= display_len {
            raw.len()
        } else {
            leading + used
        };
        used > 0
    });
}

/// 全拼对不上时用的简拼图；走不通时返回 None。
///
/// - 全是声母（zg、jzm）：纯简拼，和以前一样；
/// - 有韵母（kyi、yongzwen）：全拼混简拼，每个音节可以打全也可以只打声母。
///   全拼加补全已经能解释时（打到一半的 yanzhon）不用：结果一样，混简拼的路径却多得多，
///   长句逐键会从几毫秒涨到几十毫秒。`completion_explains` 是「全拼加补全、不靠纠错能走完」。
fn abbrev_graph(
    parsed: &crate::syllable::ParsedInput,
    completion_explains: bool,
) -> Option<SyllableGraph> {
    let all_initials = parsed
        .letters
        .iter()
        .all(|&b| crate::syllable::is_jianpin_letter(b));
    if !all_initials && completion_explains {
        return None;
    }
    let graph = SyllableGraph::build(
        parsed,
        GraphOptions {
            mode: if all_initials {
                GraphMode::Jianpin
            } else {
                GraphMode::Mixed
            },
            allow_erhua: false,
            typo: false,
            completion: false,
        },
    );
    graph.has_complete_path().then_some(graph)
}

/// 翻页长尾（[`Engine::append_more_candidates`] 补在前几页后面的）分几层，按这里的先后排。
///
/// 整套候选的层次（从前往后）：束搜索的整句 / 整词（[`protect_exact_input`]、[`compose_candidates`] 定先后，
/// 用户选过的提前），整个输入对得上的词库同音词（插在束搜索的整词后面），句首候选，然后是这里的长尾。
/// 输入框里显示的切法是用户看着打的那一种：整句不对时接下来多半是按它一个字一个字选，所以它的常用字排在
/// 换一种切法才对得上的词（ling li | an jie 的「凌厉」）前面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TailTier {
    /// 用完整个输入、束搜索没留下的（纠错、补全出来的整词等）
    Whole,
    /// 按显示的切法、从开头起的多字词
    HeadWord,
    /// 按显示的切法、第一个音节的常用字
    HeadChar,
    /// 换一种切法才对得上的多字词（houxuanci 的「后续」= hou xu | an ci）
    OtherSplitWord,
    /// 第一个音节的生僻字（频次小于 1，见 [`crate::lexicon::LexEntry::is_rare`]）
    RareChar,
    /// 换一种切法才对得上的单字
    OtherSplitChar,
}

/// 长尾里的生僻字（[`crate::lexicon::LexEntry::is_rare`]：频次不到 1 的单字）。
fn is_rare_char(c: &Candidate) -> bool {
    c.words.len() == 1 && crate::lexicon::is_rare_char(&c.words[0].text, c.words[0].freq)
}

/// 全拼和只打声母的音节混着的候选（k yi -> 可以，yong z wen -> 用中文）。
fn is_mixed_jianpin(c: &Candidate) -> bool {
    c.features.full_jianpin > 0.0
        && c.pinyin
            .split_whitespace()
            .any(|s| !crate::syllable::is_abbrev_syllable(s))
}

/// 最后一个音节之前就有只打了声母的音节。
fn abbrev_before_last(c: &Candidate) -> bool {
    let syllables: Vec<&str> = c.pinyin.split_whitespace().collect();
    syllables.len() >= 2
        && syllables[..syllables.len() - 1]
            .iter()
            .any(|s| crate::syllable::is_abbrev_syllable(s))
}

/// 原始串 / 英文候选（append_raw_candidate 插进来的）。
fn is_raw_candidate(c: &Candidate) -> bool {
    c.words.len() == 1 && c.words[0].pinyin.is_empty() && c.features.coverage_score == 0.0
}

/// 中英混排候选（append_mixed_cn_en_candidates 生成，同时含中文词与 ASCII 英文段）。
fn is_mixed_cn_en_candidate(c: &Candidate) -> bool {
    c.words.len() >= 2
        && c.words.iter().any(|w| !w.text.is_ascii())
        && c.words
            .iter()
            .any(|w| w.text.is_ascii() && w.text.bytes().any(|b| b.is_ascii_alphabetic()))
}

/// 整个输入是不是只有一个音节、两个音节……（按第一个纯中文候选的拼音数）。
fn syllable_count(result: &[Candidate]) -> usize {
    result
        .iter()
        .find(|c| !is_raw_candidate(c) && !is_mixed_cn_en_candidate(c))
        .map(|c| c.pinyin.split_whitespace().count())
        .unwrap_or(0)
}

/// 整句候选：几个中文词拼起来的、用完整个输入的候选（排除中英混排以免被误当硬凑整句筛掉）。
fn is_sentence(c: &Candidate) -> bool {
    c.words.len() >= 2 && !is_raw_candidate(c) && !is_mixed_cn_en_candidate(c)
}

/// 两个候选只差最后一个字（横向候选词 / 横向候选此）。
///
/// 这种候选没必要单独占位置：用户选整句的开头（横向候选），再选最后一个字就行。
fn differs_only_at_tail(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    a.len() == b.len() && a.len() >= 2 && a[..a.len() - 1] == b[..b.len() - 1]
}

/// 整句候选最多留几个：越长的输入越可能要换个整句，短输入的「整句」多半是两个单字的拼凑。
fn sentence_cap(syllables: usize) -> usize {
    match syllables {
        0..=2 => 1,
        3 => 2,
        _ => 3,
    }
}

/// 第一个整句候选按词边界逐级截断的前缀候选（如「我今天晚上要加班」->「我今天晚上要」「我今天晚上」「我今天」）。
///
/// 只给精确全拼的整句，每个前缀至少两个音节（单音节由词典句首词覆盖）。
/// consumed 先存「用掉的字母数」（不含隔音符），由调用方换算成字节。
fn sentence_heads(result: &[Candidate], normalized: &str) -> Vec<Candidate> {
    let Some(top) = result.iter().find(|c| !is_raw_candidate(c)) else {
        return Vec::new();
    };
    if !is_sentence(top)
        || top.features.typo_count > 0.0
        || top.features.prefix_completion > 0.0
        || top.features.full_jianpin > 0.0
    {
        return Vec::new();
    }
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let mut out = Vec::new();
    for word_count in (1..top.words.len()).rev() {
        let head_words = &top.words[..word_count];
        let syllables: Vec<&str> = head_words
            .iter()
            .flat_map(|w| w.pinyin.split_whitespace())
            .collect();
        if syllables.len() < 2 || head_words.iter().any(|w| !w.known) {
            continue;
        }
        let joined = syllables.concat();
        if !letters.starts_with(&joined) {
            continue;
        }
        out.push(Candidate {
            text: head_words.iter().map(|w| w.text.as_str()).collect(),
            pinyin: syllables.join(" "),
            score: top.score,
            features: Feature::default(),
            words: head_words.to_vec(),
            consumed: joined.len(),
        });
    }
    out
}

/// 判断候选是否为「完全精确匹配」（每个音节都精确对应输入字母，无补全、无简拼、无模糊音、无纠错）。
fn is_complete_exact(c: &Candidate) -> bool {
    c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.other_completion == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
        && !c.words.is_empty()
        && c.words.iter().all(|w| w.known)
}

/// 全长候选的精确度分层：当首选已是完全精确匹配时，将同音节数（或高置信）完全精确匹配
/// 严格排在尾音补全/简拼/模糊音与纠错之前，生僻字置后。
fn full_match_tier(c: &Candidate, top_syllables: usize) -> u8 {
    let exact = is_complete_exact(c);
    let rare = is_rare_char(c);
    let alt_low_freq_split = exact
        && top_syllables > 0
        && c.pinyin.split_whitespace().count() > top_syllables
        && c.words.iter().any(|w| w.freq < EXACT_PROTECT_MIN_FREQ);
    if exact && !rare && !alt_low_freq_split {
        0
    } else if c.features.typo_count == 0.0 && !rare && !alt_low_freq_split {
        1
    } else if c.features.typo_count > 0.0 && !rare {
        2
    } else if exact && !rare {
        3
    } else if exact {
        4
    } else {
        5
    }
}

/// 严格按匹配长度（`consumed`）从长到短稳定排序，同时保留英文/原始串候选的原始位置：
/// - 当首选已是完全精确匹配时，全长候选（`consumed >= full_len`）按「完全精确匹配 → 补全/简拼/模糊音 → 纠错 → 生僻字」稳定分层；
/// - 首选本身是合理补全/纠错/模糊兜底时（如 `zhonggu -> 中国`、`yingai -> 应该`、`mieyou -> 没有`），保留首选并保持全长顺序；
/// - 前缀匹配按 `consumed` 严格递减（N-1 音节 → … → 1 音节 → 子音节 → 单字母），同长度内常见词/非纠错在前。
fn sort_candidates_by_length_desc(result: &mut Vec<Candidate>, full_len: usize, max: usize) {
    if result.len() <= 1 {
        return;
    }
    let mut raws: Vec<(usize, Candidate)> = Vec::new();
    let mut non_raw: Vec<Candidate> = Vec::with_capacity(result.len());
    for (idx, c) in result.drain(..).enumerate() {
        if is_raw_candidate(&c) {
            raws.push((idx, c));
        } else {
            non_raw.push(c);
        }
    }
    let top_full = non_raw.iter().find(|c| c.consumed >= full_len);
    let top_is_exact = top_full.is_some_and(is_complete_exact);
    let top_syllables = top_full
        .map(|c| c.pinyin.split_whitespace().count())
        .unwrap_or(0);

    // 按 text 去重：优先保留 consumed 更长的；同 consumed 时优先保留精确度更高的（完全匹配 > 补全 > 纠错）
    let mut dedup: Vec<Candidate> = Vec::with_capacity(non_raw.len());
    let mut pos_by_text: HashMap<String, usize> = HashMap::with_capacity(non_raw.len());
    for c in non_raw {
        if let Some(&existing_idx) = pos_by_text.get(&c.text) {
            let existing = &dedup[existing_idx];
            let better = c.consumed > existing.consumed
                || (c.consumed == existing.consumed
                    && full_match_tier(&c, top_syllables)
                        < full_match_tier(existing, top_syllables));
            if better {
                dedup[existing_idx] = c;
            }
        } else {
            pos_by_text.insert(c.text.clone(), dedup.len());
            dedup.push(c);
        }
    }
    // 稳定排序：consumed 降序；全长在首选为精确匹配时按精确度分层；前缀内按 (纠错, 补全/简拼, 生僻字) 升序
    dedup.sort_by(|a, b| {
        b.consumed.cmp(&a.consumed).then_with(|| {
            if a.consumed >= full_len {
                if top_is_exact {
                    full_match_tier(a, top_syllables).cmp(&full_match_tier(b, top_syllables))
                } else {
                    std::cmp::Ordering::Equal
                }
            } else {
                let rank = |c: &Candidate| {
                    (
                        c.features.typo_count > 0.0,
                        c.features.prefix_completion > 0.0 || c.features.full_jianpin > 0.0,
                        is_rare_char(c),
                    )
                };
                rank(a).cmp(&rank(b))
            }
        })
    });
    dedup.truncate(max.saturating_sub(raws.len()).max(1));
    for (at, c) in raws {
        let pos = at.min(dedup.len());
        dedup.insert(pos, c);
    }
    for i in 1..dedup.len() {
        if dedup[i].score >= dedup[i - 1].score {
            dedup[i].score = dedup[i - 1].score - 1e-3;
        }
    }
    *result = dedup;
}

/// 把整句候选和句首候选排成最终列表，总数不超过 max（原始串/英文候选不会被截掉，位置不变）。
///
/// 照着微信输入法的做法：整句只留几个，而且只差最后一个字的整句不留；
/// 然后是整个输入正好是一个词的候选（同音词），再是句首候选——长的在前、单字在后。
/// 长输入（4 个音节以上）的第一个整句常常不全对，最好的句首候选放第二位。
fn compose_candidates(result: &mut Vec<Candidate>, prefix: Vec<Candidate>, max: usize) {
    let syllables = syllable_count(result);
    let cap = sentence_cap(syllables);
    // 原始串记下原来的位置，排完再插回去
    let raw: Vec<(usize, Candidate)> = result
        .iter()
        .enumerate()
        .filter(|(_, c)| is_raw_candidate(c))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    let whole: Vec<Candidate> = std::mem::take(result)
        .into_iter()
        .filter(|c| !is_raw_candidate(c))
        .collect();

    let mut kept: Vec<Candidate> = Vec::new();
    let mut sentences = 0usize;
    // 第一名是打全了的、词库里的整词（你好；纠错出来的也算：zhognguo -> 中国）时，比它差
    // JUNK_SENTENCE_MARGIN 以上的整句（泥 | 好、点 | 脑、钟 | 国）是硬凑的，不占位置；用户选过的照留。
    // 模糊音兜底加进来的词（模糊音关着时，ninke 接着上文出「宁可」）不算：照着打的读音（您 | 可）
    // 只能排在它后面，不能被它当成硬凑的整个筛掉
    // 纠错出来的词只在没有照着打的读法时才当基准（zhognguo 本来就读不通）：meiyuo 的「没有」（yuo 当成 you）
    // 当基准的话，照着打的「没雨哦」这些整句全被当成硬凑的去掉，纠错就成了「替换」
    let typed_exists = whole.iter().any(|c| c.features.typo_count == 0.0 && !c.features.fuzzy);
    let top_word = whole
        .first()
        .filter(|c| {
            c.words.len() == 1
                && c.words[0].known
                && c.features.prefix_completion == 0.0
                && !c.features.fuzzy
                && (c.features.typo_count == 0.0 || !typed_exists)
        })
        .map(|c| c.score);
    // 照着打的候选（不纠错、不是模糊音兜底的）
    let typed = |c: &Candidate| c.features.typo_count == 0.0 && !c.features.fuzzy;
    for c in whole {
        if is_sentence(&c) {
            let junk = top_word.is_some_and(|top| top - c.score > JUNK_SENTENCE_MARGIN);
            if junk && c.features.history_use_count == 0.0 {
                continue;
            }
            let first = kept.is_empty();
            // 整句的名额被纠错出来的整句占满、前面一个照着打的都没有时，照着打的这一句照样留：接着上文打 weihuj，
            // 前面全是「委会」「维护」这些纠错的，照着打的「委户籍」「维护及」以前一个都不剩（纠错只能「加」候选）
            // 反过来也一样：纠错出来的整句让到照着打的后面以后（chaikaibaozhua 的「拆开爆炸」让给「拆开抱住啊」），
            // 名额可能已经被照着打的整句占满；最好的那一条纠错整句照样留着（放在句首词后面），纠错才是「加」了候选
            let corrected = |c: &Candidate| c.features.typo_count > 0.0;
            let over_cap = sentences >= cap
                && !(typed(&c) && !kept.iter().any(typed))
                && !(corrected(&c) && !kept.iter().any(corrected));
            if !first
                && (over_cap || kept.iter().any(|k| differs_only_at_tail(&k.text, &c.text)))
            {
                continue;
            }
            sentences += 1;
        }
        kept.push(c);
    }

    // 同字时留照着打的那条：lingjias 的句首词「凌驾」（ling jia，s 留着接着打）和把 s 当成多按的键纠出来的整词
    // 「凌驾」字一样，以前留的是纠错的整词（排在句首单字后面），照着打的句首词被它去重掉了，选它还会把刚打的 s 吞掉。
    // 排第一的那条不动：它是纠错的时（chaoxik 的「抄袭」、nihaoo 的「你好」，纠了以后音节更少）就是正经候选
    let mut index = 0usize;
    kept.retain(|r| {
        index += 1;
        index == 1
            || r.features.typo_count == 0.0
            || !prefix
                .iter()
                .any(|p| p.features.typo_count == 0.0 && p.text == r.text)
    });
    let mut seen: HashMap<String, ()> = HashMap::new();
    let prefix: Vec<Candidate> = prefix
        .into_iter()
        .filter(|p| !kept.iter().any(|r| r.text == p.text))
        .filter(|p| seen.insert(p.text.clone(), ()).is_none())
        .collect();

    // 排第一的没纠错时，纠错出来的整句/整词放到句首词后面：`bujianyi` 打的就是
    // 不建议，「古剑一」（b 当 g）不该排在「不见」前面
    let exact_first = kept.first().is_some_and(|c| c.features.typo <= 0.0);
    let (mut kept, mut corrected): (Vec<Candidate>, Vec<Candidate>) = if exact_first {
        kept.into_iter().partition(|c| c.features.typo <= 0.0)
    } else {
        (kept, Vec::new())
    };
    // 但第一名只是几个单字硬凑的整句（tianqu -> 天 | 去），而纠一处错就是个词（天气）时，
    // 这个词放第二位：打的多半是这个词，只是按错了一个键
    let weak_top = kept.first().is_some_and(|c| {
        is_sentence(c)
            && c.features.history_use_count == 0.0
            && c.words.iter().all(|w| w.pinyin.split_whitespace().count() == 1)
    });
    if weak_top {
        let top = kept[0].score;
        let found = corrected.iter().position(|c| {
            c.words.len() == 1 && c.features.typo_count == 1.0 && top - c.score <= TYPO_WORD_GAP
        });
        if let Some(i) = found {
            let word = corrected.remove(i);
            kept.insert(1, word);
        }
    }
    let mut merged: Vec<Candidate> =
        Vec::with_capacity(kept.len() + prefix.len() + corrected.len());
    merged.extend(kept);
    merged.extend(corrected);
    merged.extend(prefix);
    merged.truncate(max.saturating_sub(raw.len()).max(1));
    for (at, c) in raw {
        let at = at.min(merged.len());
        merged.insert(at, c);
    }
    // 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变
    for i in 1..merged.len() {
        if merged[i].score >= merged[i - 1].score {
            merged[i].score = merged[i - 1].score - 1e-3;
        }
    }
    *result = merged;
}

/// [`compose_candidates`]：整句比排第一的整词差多少（自然对数）就算硬凑的。
/// 实测 你好 −6.6 vs 泥 | 好 −15.5，电脑 −7.6 vs 点 | 脑 −14.8；整句评测不受影响。
const JUNK_SENTENCE_MARGIN: f64 = 3.0;

/// [`compose_candidates`]：纠一处错得到的词最多比单字硬凑的第一名差多少，还能排第二。
/// 实测 tianqu：天 | 去 −11.1，天气（纠一处）−15.9，差 4.8。
const TYPO_WORD_GAP: f64 = 6.5;

/// 第一个候选是英文词表里的词（iPhone、hello）时，去掉硬解出来的中文：两处纠错的（屁 | 好呢）、
/// 中间夹着只打了声母的音节的（合理[he l] | 了哦）。返回是不是只剩英文了。
fn drop_forced_chinese(result: &mut Vec<Candidate>) -> bool {
    let english_first = result.len() > 1
        && result
            .first()
            .is_some_and(|c| is_raw_candidate(c) && c.words[0].known);
    if !english_first {
        return false;
    }
    let has_exact_chinese = result.iter().any(|c| {
        !is_raw_candidate(c)
            && c.features.typo_count == 0.0
            && !is_mixed_jianpin(c)
            && !c.words.is_empty()
            && c.words.iter().all(|w| w.known)
    });
    result.retain(|c| {
        is_raw_candidate(c)
            || !(c.features.typo_count >= 2.0
                || (!has_exact_chinese && c.features.typo_count >= 1.0)
                || (is_mixed_jianpin(c) && abbrev_before_last(c)))
    });
    result.len() == 1
}

/// [`Engine::fuzzy_fallback`]：模糊音读出的词要比精确读音的第一名高出多少（自然对数）才给出来。
const FUZZY_FALLBACK_LEAD: f64 = 2.0;

/// 只走精确全拼边（不纠错、不补全、不带儿化）、最多 depth 个音节的切法，最多 8 种。
fn exact_segmentations(
    graph: &SyllableGraph,
    pos: usize,
    depth: usize,
    path: &mut Vec<crate::graph::Edge>,
    out: &mut Vec<Vec<crate::graph::Edge>>,
) {
    if pos == graph.len() {
        out.push(path.clone());
        return;
    }
    if depth == 0 || out.len() >= 8 {
        return;
    }
    for edge in graph.edges_from(pos) {
        let plain = matches!(edge.kind, crate::graph::EdgeKind::Full { erhua: false, .. });
        if edge.typo || edge.completion > 0 || !plain {
            continue;
        }
        path.push(*edge);
        exact_segmentations(graph, edge.end, depth - 1, path, out);
        path.pop();
    }
}

fn dedupe_by_text(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut best: HashMap<String, Candidate> = HashMap::new();
    for candidate in candidates {
        match best.entry(candidate.text.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) => {
                if candidate.score > slot.get().score {
                    slot.insert(candidate);
                }
            }
        }
    }
    best.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::MemoryLexicon;
    use crate::lm::BigramLm;

    fn engine(tsv: &str) -> Engine {
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        Engine::new(lexicon, lm)
    }

    fn default_engine() -> Engine {
        engine(concat!(
            "xian\t先\t1000\n",
            "xi an\t西安\t500\n",
            "xi\t西\t400\n",
            "an\t安\t300\n",
            "zhong guo\t中国\t800\n",
            "ni hao\t你好\t100000\n",
            "hua r\t花儿\t100\n",
        ))
    }

    #[test]
    fn history_boosts_selection() {
        let e = engine("shi\t是\t900\nshi\t事\t800\n");
        let first = e.input_at("shi", 1_000_000);
        assert_eq!(first[0].text, "是", "默认按频次");

        for i in 0..5 {
            e.record_selection_at("事", 1_000_000 + i);
        }
        assert_eq!(e.history_count("事"), 5);

        let after = e.input_at("shi", 1_000_100);
        assert_eq!(
            after[0].text,
            "事",
            "选过多次的词应当排到前面: {:?}",
            after.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn all_picked_chars_follow_the_first_candidate() {
        let e = engine(concat!(
            "ma\t吗\t100000\n",
            "ma\t麻\t50000\n",
            "ma\t骂\t1\n",
            "ma\t马\t1\n",
            "ma\t妈\t1\n",
        ));
        assert_eq!(
            e.input_at("ma", 1_000_000)[0].text,
            "吗",
            "没选过时按词频"
        );
        // 粤语用户常选的几个生僻字各选几次：都要排到第一页，不只提最常选的那个
        e.record_selection_at("马", 1_000_001);
        e.record_selection_at("妈", 1_000_002);
        e.record_selection_at("妈", 1_000_003);
        e.record_selection_at("骂", 1_000_004);
        e.record_selection_at("骂", 1_000_005);
        e.record_selection_at("骂", 1_000_006);
        let after = e.input_at("ma", 1_000_100);
        let texts: Vec<&str> = after.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            &texts[..4],
            &["吗", "骂", "妈", "马"],
            "选过的字按次数排在第一个候选后面: {texts:?}"
        );
    }

    #[test]
    fn picked_chars_are_capped_and_decay() {
        let e = engine(concat!(
            "ma\t吗\t100000\n",
            "ma\t麻\t50000\n",
            "ma\t嘛\t40000\n",
            "ma\t骂\t1\n",
            "ma\t马\t1\n",
            "ma\t妈\t1\n",
            "ma\t蚂\t1\n",
            "ma\t玛\t1\n",
        ));
        let day = 24 * 3600 * 1000;
        // 五个生僻字各选几次：只提热度最高的三个，常用的「麻」「嘛」不被挤到后面
        for (i, (ch, n)) in [("骂", 5), ("马", 4), ("妈", 3), ("蚂", 2), ("玛", 2)]
            .into_iter()
            .enumerate()
        {
            for k in 0..n {
                e.record_selection_at(ch, (i * 10 + k) as u64);
            }
        }
        let texts: Vec<String> = e.input_at("ma", 100).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..6], &["吗", "骂", "马", "妈", "麻", "嘛"], "{texts:?}");
        // 误选一次的字：一个半月以后热度不到半次，不再提前
        let e = engine("ma\t吗\t100000\nma\t麻\t50000\nma\t嘛\t40000\nma\t骂\t1\n");
        e.record_selection_at("骂", 0);
        let texts: Vec<String> = e.input_at("ma", day).into_iter().map(|c| c.text).collect();
        assert_eq!(texts[1], "骂", "刚选过的提前: {texts:?}");
        let texts: Vec<String> = e.input_at("ma", 45 * day).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..3], &["吗", "麻", "嘛"], "一个半月以后回到原位: {texts:?}");
    }

    #[test]
    fn picked_word_still_first_when_a_char_is_picked_more() {
        // 「先」最常用，选过的「鲜」（选得比「西安」多）排第二，选过的词「西安」照样排第一
        let e = engine("xian\t先\t100000\nxian\t线\t50000\nxi an\t西安\t500\nxian\t鲜\t1\n");
        for t in 0..3 {
            e.record_selection_at("鲜", t);
        }
        e.record_selection_at("西安", 10);
        e.record_selection_at("西安", 11);
        let texts: Vec<String> = e.input_at("xian", 100).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..3], &["西安", "鲜", "先"], "{texts:?}");
    }

    #[test]
    fn old_selection_still_ranks_above_unused_word() {
        // 以前的历史特征按 ln(1+秒) 扣分：一天前选过的词反而排在没选过的后面
        let e = engine("shi\t是\t900\nshi\t事\t800\n");
        e.record_selection_at("事", 0);
        e.record_selection_at("事", 1);
        let day = 24 * 3600 * 1000;
        let after = e.input_at("shi", day);
        assert_eq!(
            after[0].text,
            "事",
            "{:?}",
            after.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        // 半年不用就退回去
        let later = e.input_at("shi", 180 * day);
        assert_eq!(later[0].text, "是");
    }

    #[test]
    fn custom_words_rank_first_and_reload_replaces() {
        let e = engine(concat!(
            "ni hao\t你好\t332885\n",
            "zhang san\t张三\t20000\n",
            "zhang\t张\t500000\n",
            "san\t三\t500000\n",
        ));
        e.lexicon()
            .set_custom_tsv("# 注释\nni hao\t妮好\nwo de you xiang\t我的邮箱\nbad xx\t坏\n");
        assert_eq!(e.lexicon().custom_words().len(), 2, "不合法的拼音跳过");
        assert_eq!(e.input_at("nihao", 1)[0].text, "妮好");
        assert_eq!(e.input_at("wodeyouxiang", 1)[0].text, "我的邮箱");
        // 自定义词不进用户词库，保存时不会写出去
        assert!(e.user_words().is_empty());

        e.lexicon().set_custom_tsv("zhang san\t章三\n");
        assert_eq!(e.input_at("nihao", 1)[0].text, "你好", "旧的自定义词去掉了");
        assert_eq!(e.input_at("zhangsan", 1)[0].text, "章三");
        e.lexicon().set_custom_tsv("");
        assert_eq!(e.input_at("zhangsan", 1)[0].text, "张三");
    }

    #[test]
    fn learned_pair_fixes_homophone_inside_sentence() {
        let e = engine(concat!(
            "wo men\t我们\t900000\n",
            "zai\t在\t900000\n",
            "zai\t再\t300000\n",
            "tao lun\t讨论\t50000\n",
        ));
        let first = e.input_at("womenzaitaolun", 10);
        assert_eq!(first[0].text, "我们在讨论", "没学之前按词频");
        // 用户一段一段选出「我们再讨论」：我们 -> 再 -> 讨论
        e.set_context("");
        e.record_selection_at("我们", 10);
        e.set_context("我们");
        e.input_at("zaitaolun", 10);
        e.record_selection_at("再", 11);
        e.set_context("我们再");
        e.input_at("taolun", 11);
        e.record_selection_at("讨论", 12);
        e.set_context("");

        let after = e.input_at("womenzaitaolun", 20);
        assert_eq!(
            after[0].text,
            "我们再讨论",
            "{:?}",
            after.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn previous_commit_is_context_for_next_word() {
        let e = engine("zai\t在\t900000\nzai\t再\t300000\nhui tou\t回头\t1000\nhui\t回\t1000\n");
        // 上一次上屏的是「回头」，这次打 zai：学过「回头 -> 再」以后排第一
        e.input_at("huitou", 1);
        e.record_selection_at("回头", 1);
        e.set_context("回头");
        e.input_at("zai", 1);
        e.record_selection_at("再", 2);

        e.set_context("回头");
        e.input_at("huitou", 3);
        e.record_selection_at("回头", 3);
        let with_context = e.input_at("zai", 4);
        assert_eq!(with_context[0].text, "再");

        // 光标前不是「回头」时不受影响（「再」本身选过一次，热度还在，所以换个更远的时间）
        e.set_context("别的");
        let without = e.input_at("zai", 4 + 365 * 24 * 3600 * 1000);
        assert_eq!(without[0].text, "在");
    }

    #[test]
    fn history_survives_save_and_load() {
        let tsv = "shi\t是\t900\nshi\t事\t800\n";
        let e = engine(tsv);
        e.record_selection_at("事", now_ms());
        let dir = std::env::temp_dir().join(format!("wowtype-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        e.save_history(&path).unwrap();

        let fresh = engine(tsv);
        assert!(fresh.load_history(&path).unwrap() >= 1);
        assert_eq!(fresh.input("shi")[0].text, "事");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rare_chars_listed_last_and_never_in_sentences() {
        // 频次小于 1 的单字是大字表补进来的（tools/rime2tsv.py --extra-chars）：
        // 一个音节的字要全列出来，但只排在最后，也不拿来组句
        let mut e = engine(concat!(
            "shi\t是\t9000\nshi\t十\t8000\nshi\t时\t7000\n",
            "shi shi\t事实\t5000\n",
            "shi\t𠯜\t0.7\nshi\t䊓\t0.8\nshi\t戠\t0.9\n",
        ));
        e.set_max_candidates(1000);
        // 默认不列扩展 B 区以后的字（常见字体显示成方块），基本区、扩展 A 照常
        let texts: Vec<String> = e.input("shi").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t == "𠯜"), "{texts:?}");
        assert!(
            texts.iter().any(|t| t == "䊓") && texts.iter().any(|t| t == "戠"),
            "{texts:?}"
        );

        e.set_rare_ext_chars(true);
        let list = e.input("shi");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"是"), "{texts:?}");
        let at = |t: &str| texts.iter().position(|x| *x == t);
        for ch in ["是", "十", "时", "戠", "䊓", "𠯜"] {
            assert!(at(ch).is_some(), "{ch} 要列出来：{texts:?}");
        }
        assert!(at("时") < at("戠"), "常用字在前：{texts:?}");
        assert!(
            at("戠") < at("䊓") && at("䊓") < at("𠯜"),
            "基本区、扩展 A、扩展 B：{texts:?}"
        );

        let list = e.input("shishi");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"事实"), "{texts:?}");
        let rare = ['𠯜', '䊓', '戠'];
        for c in &list {
            if c.text.chars().count() > 1 {
                assert!(
                    !c.text.chars().any(|ch| rare.contains(&ch)),
                    "整句不用生僻字：{texts:?}"
                );
            }
        }
        assert!(texts.contains(&"𠯜"), "第一个音节的字也要列全：{texts:?}");

        // 简拼不带生僻字
        let texts: Vec<String> = e.input("sh").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t == "𠯜"), "{texts:?}");
    }

    #[test]
    fn ext_chars_hidden_by_char_not_by_freq() {
        // 通用规范汉字表里的扩展区字（𬭩）照常出；别的扩展区单字不管频次多少都藏（万象词库
        // 把它们记成普通单字）；含这些字的词不受影响
        let mut e = engine(concat!(
            "yang\t氧\t9000\nyang\t𬭩\t0.7\nyang\t𪦲\t600\n",
            "an kang\t𩽾𩾌\t50\n",
        ));
        e.set_max_candidates(100);
        let texts: Vec<String> = e.input("yang").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "𬭩"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "𪦲"), "{texts:?}");
        let texts: Vec<String> = e.input("ankang").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("𩽾𩾌"), "{texts:?}");
        e.set_rare_ext_chars(true);
        let texts: Vec<String> = e.input("yang").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "𪦲"), "{texts:?}");
    }

    #[test]
    fn lookup_common_drops_rare_chars() {
        let lex = MemoryLexicon::from_tsv_str("shi\t是\t9000\nshi\t𬤊\t0.7\nshi shi\t事实\t0.5\n")
            .unwrap();
        let shi = crate::syllable::id_of("shi").unwrap();
        let q = [SyllableQuery::Full {
            id: shi,
            erhua: false,
        }];
        let all: Vec<String> = lex.lookup(&q).into_iter().map(|e| e.word).collect();
        let common: Vec<String> = lex.lookup_common(&q).into_iter().map(|e| e.word).collect();
        assert_eq!(all, ["是", "𬤊"]);
        assert_eq!(common, ["是"]);
        // 只看单字：低频的词照样能组句
        let two: Vec<String> = lex
            .lookup_common(&[q[0], q[0]])
            .into_iter()
            .map(|e| e.word)
            .collect();
        assert_eq!(two, ["事实"]);
    }

    #[test]
    fn other_split_heads_come_before_chars() {
        // houxuanci 也能切成 hou xu | an ci：「后续」排在生僻字前面（常用字之后）
        let mut e = engine(concat!(
            "hou xuan ci\t候选词\t3000\nhou xuan\t候选\t4000\n",
            "hou xu\t后续\t3000\nan\t按\t5000\n",
            "hou\t后\t9000\nhou\t侯\t300\nhou\t㕈\t0.8\n",
            "xuan\t选\t8000\nci\t此\t90000\nci\t词\t70000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("houxuanci");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        assert!(at("后续").is_some(), "{texts:?}");
        assert!(at("后续") < at("㕈"), "{texts:?}");
        assert!(at("候选") < at("后续"), "正常切分的词在前：{texts:?}");
    }

    #[test]
    fn first_syllable_chars_come_before_other_splits() {
        // linglianjie：输入框里切的是 ling'lian'jie。第一页放不下的 ling 的常用字（零）要排在
        // 换一种切法的词（ling li | an jie 的「凌厉」）前面；li | ng lian jie 不算一种切法
        let mut e = engine(concat!(
            "ling\t令\t9000\nling\t灵\t8000\nling\t领\t7000\nling\t另\t6000\n",
            "ling\t凌\t5000\nling\t玲\t4000\nling\t零\t3000\nling\t龄\t2000\n",
            "ling\t㖫\t0.8\n",
            "ling li\t凌厉\t3000\nling li\t伶俐\t2000\n",
            "li\t里\t90000\nli\t力\t80000\nng\t嗯\t5000\n",
            "lian jie\t连接\t5000\nlian\t连\t5000\njie\t接\t5000\nan\t按\t5000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("linglianjie");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        // 严格按长度递减：凌厉(6) 在 零/龄(4) 前，零/龄(4) 在生僻字 㖫(4) 与子音节 里/力(2) 前
        assert!(at("凌厉").is_some() && at("伶俐").is_some(), "{texts:?}");
        for common in ["零", "龄"] {
            assert!(at(common).is_some(), "{texts:?}");
            assert!(at("凌厉") < at(common), "更长匹配 凌厉(6) 应在 {common}(4) 前：{texts:?}");
            assert!(at(common) < at("㖫"), "{common} 应在同长度生僻字前：{texts:?}");
            assert!(at(common) < at("里"), "{common}(4) 应在更短子音节 里(2) 前：{texts:?}");
        }
    }

    #[test]
    fn other_split_chars_come_last() {
        // fangan 也能切成 fan | gan：「反」排在 fang 的所有单字（包括生僻字）后面
        let mut e = engine(concat!(
            "fang an\t方案\t9000\n",
            "fang\t放\t9000\nfang\t方\t8000\nfang\t房\t7000\nfang\t防\t6000\n",
            "fang\t访\t5000\nfang\t仿\t4000\nfang\t纺\t3000\nfang\t㑂\t0.8\n",
            "fan\t反\t90000\ngan\t干\t9000\nan\t按\t5000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("fangan");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        assert!(at("反").is_some(), "换切法的单字还在：{texts:?}");
        assert!(at("纺") < at("反"), "{texts:?}");
        assert!(at("㑂") < at("反"), "{texts:?}");
    }

    #[test]
    fn long_input_keeps_few_sentences_then_words_and_chars() {
        let e = engine(concat!(
            "heng xiang\t横向\t5000\n",
            "hou xuan ci\t候选词\t3000\n",
            "hou xuan\t候选\t4000\n",
            "heng\t横\t3000\nheng\t恒\t2000\nheng\t衡\t1000\n",
            "ci\t此\t90000\nci\t次\t80000\nci\t词\t70000\nci\t刺\t20000\n",
            "xiang\t向\t5000\nhou\t后\t9000\nxuan\t选\t8000\n",
        ));
        let list = e.input("hengxianghouxuanci");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let sentences = list
            .iter()
            .filter(|c| c.words.len() >= 2 && c.consumed == 18)
            .count();
        assert!(sentences <= 3, "整句最多 3 个：{texts:?}");
        // 只差最后一个字的整句不重复出现
        let tail_variants = texts
            .iter()
            .filter(|t| t.starts_with("横向候选") && t.chars().count() == 5)
            .count();
        assert_eq!(tail_variants, 1, "{texts:?}");
        assert!(texts.contains(&"横向"), "{texts:?}");
        assert!(texts.contains(&"横"), "后面要有单字：{texts:?}");
        let word = texts.iter().position(|t| *t == "横向").unwrap();
        let single = texts.iter().position(|t| *t == "横").unwrap();
        assert!(word < single, "词在单字前面：{texts:?}");
    }

    #[test]
    fn sentence_head_is_offered_for_long_input() {
        let e = engine(concat!(
            "wo\t我\t900000\n",
            "jin tian\t今天\t100000\n",
            "wan shang\t晚上\t100000\n",
            "yao\t要\t500000\n",
            "jia ban\t加班\t20000\n",
            "jia ban\t甲板\t19000\n",
        ));
        let list = e.input("wojintianwanshangyaojiaban");
        let head = list
            .iter()
            .find(|c| c.text == "我今天晚上要")
            .unwrap_or_else(|| panic!("{:?}", list.iter().map(|c| &c.text).collect::<Vec<_>>()));
        assert_eq!(head.consumed, "wojintianwanshangyao".len());
    }

    /// 模拟词级 LM 的句首（`<s>`）分：只给「何」一个很大的提升。
    struct SentenceStartBoost;

    impl LanguageModel for SentenceStartBoost {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            if prev.is_none() && cur == "何" {
                5.0
            } else {
                0.0
            }
        }
    }

    #[test]
    fn single_syllable_candidates_follow_word_frequency() {
        // 打 he 时「和」比「何」常用，句首 LM 分不该把「何」抬上来。
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("he\t和\t100000\nhe\t何\t10000\nhe\t合\t1000\n").unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(SentenceStartBoost));
        let texts: Vec<String> = e.input("he").into_iter().map(|c| c.text).collect();
        let at = |word: &str| texts.iter().position(|t| t == word);
        assert_eq!(texts.first().map(String::as_str), Some("和"), "{texts:?}");
        assert!(at("何") < at("合"), "{texts:?}");
    }

    #[test]
    fn single_syllable_ranking_ignores_lm_weight() {
        // 句首分加的时候乘了 lm_weight，减的时候也要乘同一个数：不管权重多少，
        // 单音节的候选和分数都只看字频（#200 按长度调权重时减的是没乘系数的，shi 的「十」掉到第 9）
        let ranked = |lm_weight: f64| {
            let lexicon: Arc<dyn Lexicon> = Arc::new(
                MemoryLexicon::from_tsv_str("he\t和\t100000\nhe\t何\t10000\nhe\t合\t1000\n")
                    .unwrap(),
            );
            let mut config = EngineConfig::default();
            config.beam.lm_weight = lm_weight;
            Engine::new(lexicon, Arc::new(SentenceStartBoost))
                .with_config(config)
                .input("he")
                .into_iter()
                .map(|c| (c.text, c.score))
                .collect::<Vec<_>>()
        };
        let reference = ranked(1.0);
        for lm_weight in [0.5, 0.7, 1.5] {
            let got = ranked(lm_weight);
            let texts = |r: &[(String, f64)]| r.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
            assert_eq!(texts(&got), texts(&reference), "lm_weight {lm_weight}");
            for (a, b) in got.iter().zip(&reference) {
                assert!((a.1 - b.1).abs() < 1e-9, "lm_weight {lm_weight}: {a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn single_syllable_keeps_learned_pair_bonus() {
        // 去掉的只是基础模型的句首分：用户在「快」后面选过「乐」，这个搭配加成要留着。
        // 两个引擎都选过一次「乐」（热度一样），只有 a 是在「快」后面选的。
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(
                MemoryLexicon::from_tsv_str("le\t了\t100000\nle\t乐\t10000\n").unwrap(),
            );
            Engine::new(lexicon, Arc::new(SentenceStartBoost))
        };
        // 搭配只认「上一次选的词，且光标前正好以它结尾」，所以先选前一个字
        let pick = |e: &Engine, prev: &str, word: &str| {
            e.set_context("");
            e.record_selection(prev);
            e.set_context(prev);
            e.record_selection(word);
        };
        let (a, b) = (make(), make());
        pick(&a, "快", "乐");
        pick(&b, "慢", "乐");
        let score = |e: &Engine| {
            e.set_context("");
            e.record_selection("快");
            e.set_context("快");
            e.input("le").into_iter().find(|c| c.text == "乐").map(|c| c.score)
        };
        let (sa, sb) = (score(&a).unwrap(), score(&b).unwrap());
        assert!(sa > sb, "学过的搭配没起作用：{sa} vs {sb}");
    }

    /// 模拟词级 LM 的分词缺口：「我要」是一个词，(我, 要) 从没计过数（回退分 −2.5），
    /// 偶然见过几次的 (我, 腰) 反而有 +1.5。
    struct MergedPairLm;

    impl LanguageModel for MergedPairLm {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            match (prev, cur) {
                (Some("我"), "腰") => 1.5,
                (Some("我"), _) => -2.5,
                _ => 0.0,
            }
        }

        fn knows_word(&self, word: &str) -> Option<bool> {
            Some(matches!(word, "我" | "要" | "腰" | "我要" | "今天"))
        }
    }

    #[test]
    fn domain_lm_replaces_instead_of_stacking() {
        // 领域模型：jin tian 后面接「天」比「田」常见得多
        struct Domain;
        impl LanguageModel for Domain {
            fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
                if prev == Some("今天") && cur == "天" { 2.0 } else { 0.0 }
            }
        }
        let mut e = engine("jin tian\t今天\t1000\ntian\t天\t1000\ntian\t田\t1000\n");
        let scores = |e: &Engine| -> Vec<(String, f64)> {
            e.set_context("今天");
            e.input("tian").into_iter().map(|c| (c.text, c.score)).collect()
        };
        let general = scores(&e);
        e.set_domain_lm(Some(Arc::new(Domain)));
        let once = scores(&e);
        assert_ne!(once, general, "混上领域模型要起作用");
        e.set_domain_lm(Some(Arc::new(Domain)));
        assert_eq!(scores(&e), once, "再设一次是换掉，不是再混一层");
        e.set_domain_lm(None);
        assert_eq!(scores(&e), general, "去掉以后回到通用模型");
    }

    #[test]
    fn context_merged_into_one_word_counts_as_common_pair() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("yao\t要\t1000000\nyao\t腰\t30000\n").unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(MergedPairLm));
        // 上文只有「我」和「今天我」（整段不是模型里的词）都要一样：取末尾模型认识的后缀
        for context in ["我", "今天我"] {
            e.set_context(context);
            let texts: Vec<String> = e.input("yao").into_iter().map(|c| c.text).collect();
            assert_eq!(texts.first().map(String::as_str), Some("要"), "{context}: {texts:?}");
        }
    }

    #[test]
    fn complete_syllable_keeps_its_own_characters_first() {
        // 「想」字频高得多，但 xian 已经打全了：本音节的字都排在补全出来的「想」前面；
        // 切成 xi'an 的整词「西安」分数差得不多，抬到第五个
        let mut tsv = String::from("xiang\t想\t50000000\nxi an\t西安\t400000\nxiao\t笑\t100\n");
        for (i, c) in "先现显线险仙咸鲜".chars().enumerate() {
            tsv.push_str(&format!("xian\t{c}\t{}\n", 1_000_000 - i * 100_000));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        let texts: Vec<String> = e.input("xian").into_iter().map(|c| c.text).collect();
        let at = |w: &str| texts.iter().position(|t| t == w);
        assert_eq!(texts.first().map(String::as_str), Some("先"), "{texts:?}");
        assert!(at("鲜") < at("想"), "补全的字排到了本音节的字前面：{texts:?}");
        assert_eq!(at("西安"), Some(4), "{texts:?}");
        // 没打全时照样出补全
        let texts: Vec<String> = e.input("xia").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "想"), "{texts:?}");
    }

    #[test]
    fn complete_syllable_chars_survive_crowded_completions() {
        // lia 只有「俩」（词频 99）：lian、liang、liao 补全出来的字比它常用得多，以前把束搜索
        // 这一段的名额全占了，「俩」排到第 60 个（#172）。打全的音节，本音节的字照样排在补全前面
        let mut tsv = String::from("lia\t俩\t99\nlia\t倆\t0.5\nli a\t理啊\t50\n");
        let chars: Vec<char> = ('\u{4E00}'..).take(60).collect();
        for (i, c) in chars.iter().enumerate() {
            let syllable = ["lian", "liang", "liao"][i % 3];
            tsv.push_str(&format!("{syllable}\t{c}\t{}\n", 100_000 - i * 1000));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let mut e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        e.set_max_candidates(300);
        let texts: Vec<String> = e.input("lia").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("俩"), "{texts:?}");
        // 补全出来的字接着排，生僻的异体字（倆）不提前，换切法凑的「理啊」也不提前
        assert_eq!(texts.get(1), Some(&chars[0].to_string()), "{texts:?}");
        let at = |w: &str| texts.iter().position(|t| t == w);
        assert!(at("倆").is_none_or(|i| i > 10), "{texts:?}");
        assert!(at("理啊").is_none_or(|i| i > 10), "{texts:?}");
        // 没打全的音节不受影响：lian 的字照样按词频
        let texts: Vec<String> = e.input("lian").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first(), Some(&chars[0].to_string()), "{texts:?}");
    }

    #[test]
    fn context_bigram_boosts_first_word() {
        let mut lm = BigramLm::new().with_backoff(0.001);
        lm.add_unigram("今天", 10.0);
        lm.add_unigram("天", 5.0);
        lm.add_unigram("田", 5.0);
        lm.add_bigram("今天", "天", 8.0);

        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("tian\t田\t200\ntian\t天\t100\n").unwrap());
        let e = Engine::new(lexicon, Arc::new(lm));

        let before = e.input_at("tian", 1);
        assert_eq!(before[0].text, "田", "没有上下文时按频次");

        e.set_context("今天");
        let after = e.input_at("tian", 1);
        assert_eq!(
            after[0].text,
            "天",
            "上下文应当把 天 提上来: {:?}",
            after.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        let tian = after.iter().find(|c| c.text == "天").unwrap();
        let tian_farm = after.iter().find(|c| c.text == "田").unwrap();
        assert!(tian.features.with_context == 1.0);
        assert!(
            tian.features.context_bigram_score > tian_farm.features.context_bigram_score,
            "{} vs {}",
            tian.features.context_bigram_score,
            tian_farm.features.context_bigram_score
        );
    }

    #[test]
    fn user_word_is_usable() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(e.add_user_word("wo wo te", "我特", 5000.0).is_ok());
        assert_eq!(e.user_words().len(), 1);
        let cands = e.input("wowote");
        assert!(
            cands.iter().any(|c| c.text == "我特"),
            "用户词应当能输入: {:?}",
            cands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        assert!(e.remove_user_word("我特"));
        let after = e.input("wowote");
        assert!(!after.iter().any(|c| c.text == "我特"));
    }

    #[test]
    fn forget_word_clears_learning_and_saves_empty_dict() {
        let e = engine("ni hao\t你好\t10\n");
        e.add_user_word("wo wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        e.set_context("我特");
        e.record_selection("你好");
        assert_eq!(e.pair_count(), 1, "我特 -> 你好");
        assert!(e.forget_word("我特"));
        assert!(e.user_words().is_empty());
        assert_eq!(e.history_count("我特"), 0);
        assert_eq!(e.pair_count(), 0, "和它有关的搭配也去掉");
        assert!(!e.forget_word("我特"), "第二次没东西可忘");

        // 用户词全删光了也要存盘，不然旧的 user.tsv 留着，重启又回来
        let dir = std::env::temp_dir().join(format!("wowtype-forget-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("user.tsv");
        std::fs::write(&path, "wo wo te\t我特\t5000\n").unwrap();
        e.save_user_dict(&path).unwrap();
        let e2 = engine("ni hao\t你好\t10\n");
        assert_eq!(e2.load_user_dict(&path).unwrap(), 0);
        std::fs::remove_dir_all(&dir).ok();

        // 自定义词不忘
        e.lexicon().set_custom_tsv("ni hao\t妮好\n");
        e.record_selection("妮好");
        assert!(!e.forget_word("妮好"));
        assert_eq!(e.history_count("妮好"), 1);
    }

    /// can_forget 和 forget_word 说的一致：学过的才是 true，只看不改（右键菜单用，#229）。
    #[test]
    fn can_forget_matches_forget_word() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(!e.can_forget("你好"), "词库里本来就有、没学过");
        assert!(!e.can_forget(""));
        e.add_user_word("wo wo te", "我特", 5000.0).unwrap();
        assert!(e.can_forget("我特"), "用户词库里的");
        assert!(e.can_forget("我特"), "问一次不改什么");
        e.record_selection("你好");
        assert!(e.can_forget("你好"), "有选词热度");
        assert!(e.forget_word("我特") && e.forget_word("你好"));
        assert!(!e.can_forget("我特") && !e.can_forget("你好"));
        e.lexicon().set_custom_tsv("ni hao\t妮好\n");
        e.record_selection("妮好");
        assert!(!e.can_forget("妮好"), "自定义词不忘");
    }

    #[test]
    fn async_save_writes_in_background() {
        let e = engine("ni hao\t你好\t10\n");
        e.add_user_word("wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        let dir = std::env::temp_dir().join(format!("wowtype-async-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (dict, history) = (dir.join("user.tsv"), dir.join("history.tsv"));
        e.save_user_dict_async(&dict).unwrap();
        e.save_history_async(&history).unwrap();
        assert_eq!(e.save_wait(None), saver::SaveStatus::Done);
        let again = engine("ni hao\t你好\t10\n");
        assert_eq!(again.load_user_dict(&dict).unwrap(), 1);
        assert!(again.load_history(&history).unwrap() >= 1);
        assert_eq!(again.history_count("我特"), 1);

        // 后台排着旧的、接着同步存新的：同步的先等旧的写完，文件里是新的
        e.remove_user_word("我特");
        e.save_user_dict_async(&dict).unwrap();
        e.add_user_word("wo te", "沃特", 5000.0).unwrap();
        e.save_user_dict(&dict).unwrap();
        let text = std::fs::read_to_string(&dict).unwrap();
        assert!(text.contains("沃特") && !text.contains("我特"), "{text}");

        // 写不了的报一次错
        e.save_history_async(dir.join("没有这个目录/history.tsv")).unwrap();
        assert!(matches!(e.save_wait(None), saver::SaveStatus::Failed(_)));
        assert_eq!(e.save_wait(Some(std::time::Duration::ZERO)), saver::SaveStatus::Done);

        // 引擎释放时先写完
        e.save_history_async(&history).unwrap();
        drop(e);
        assert!(std::fs::read_to_string(&history).unwrap().contains("我特"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_user_pinyin_rejected() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(e.add_user_word("zzz", "坏词", 1.0).is_err());
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn partial_tail_yields_completions() {
        let e = default_engine();
        let c = e.input("nih");
        assert!(
            c.iter().any(|x| x.text == "你好"),
            "nih 应当补全出 你好: {:?}",
            c.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()
        );
        let c = e.input("zhongg");
        assert!(
            c.iter().any(|x| x.text == "中国"),
            "zhongg 应当补全出 中国: {:?}",
            c.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn incomplete_last_syllable_prefers_real_word() {
        let e = default_engine();
        let c = e.input("niha");
        assert_eq!(c[0].text, "你好", "niha 应当优先给出 你好");
    }

    #[test]
    fn fuzzy_matches_zh_z() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("zhi dao\t知道\t5000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        // 纠错会把 zidao 当成漏按 h，这里只测模糊音开关；关着时的兜底另测
        e.set_typo_correction(false);
        e.set_fuzzy_fallback(false);
        assert!(
            !e.input("zidao").iter().any(|c| c.text == "知道"),
            "默认关闭模糊音时不应命中"
        );
        e.set_fuzzy(true);
        assert!(
            e.input("zidao").iter().any(|c| c.text == "知道"),
            "开启后 zi dao 应当匹配 zhi dao"
        );
    }

    #[test]
    fn fuzzy_matches_nasal() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("shang dian\t商店\t5000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_fuzzy(true);
        assert!(
            e.input("sangdian").iter().any(|c| c.text == "商店"),
            "sang dian 应当匹配 shang dian"
        );
    }

    #[test]
    fn typo_corrected_custom_word_is_not_promoted() {
        // #269：导入的自定义词里有词库本来就有的「及时」，打 nishi（n 和 j 相邻）不能把它顶到第一
        let e = engine(concat!(
            "ni shi\t你是\t300000\n",
            "ji shi\t及时\t900000\n",
            "ni\t你\t9000000\n",
            "shi\t是\t9000000\n",
        ));
        e.lexicon().set_custom_tsv("ji shi\t及时\n");
        let texts: Vec<String> = e.input("nishi").into_iter().map(|c| c.text).collect();
        assert_eq!(texts[0], "你是", "{texts:?}");
        // 照着打就是自定义词时照常排第一
        assert_eq!(e.input("jishi")[0].text, "及时");
    }

    #[test]
    fn custom_codes_and_newlines() {
        let e = default_engine();
        e.lexicon().set_custom_tsv(
            "mail\tme@example.com\nwdyx\t我的邮箱\ndi zhi\t四川省\\n宜宾市\nbad1\t不收\n",
        );
        let c = e.input("mail");
        assert_eq!(c[0].text, "me@example.com");
        assert_eq!(c[0].consumed, 4);
        assert_eq!(e.input("wdyx")[0].text, "我的邮箱");
        assert_eq!(
            e.input("dizhi")[0].text,
            "四川省\n宜宾市",
            "\\n 换成真的换行"
        );
        assert!(
            !e.input("mai").iter().any(|c| c.text == "me@example.com"),
            "要整个编码对上"
        );
        assert_eq!(unescape_custom("a\\tb\\\\c\\x"), "a\tb\\c\\x");
    }

    #[test]
    fn duplicate_letter_typo() {
        // 音节中间同一个键多按一次（nihhao）也能纠成 ni hao
        let e = engine("ni hao\t你好\t10000\n");
        assert!(e.input("nihhao").iter().any(|c| c.text == "你好"));
    }

    #[test]
    fn fuzzy_groups_filter() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "nan ren\t男人\t5000\nfu jian\t福建\t5000\nzhi dao\t知道\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let has = |e: &Engine, input: &str, word: &str| {
            e.input(input)
                .iter()
                .any(|c| c.text == word && c.consumed == input.len())
        };
        // 默认只开平翘舌和前后鼻音
        assert!(has(&e, "zidao", "知道"));
        assert!(!has(&e, "lanren", "男人"), "n/l 默认不开");
        assert!(!has(&e, "hujian", "福建"), "f/h 默认不开");
        e.set_fuzzy_groups(crate::syllable::fuzzy::NL | crate::syllable::fuzzy::FH);
        assert!(has(&e, "lanren", "男人"));
        assert!(has(&e, "hujian", "福建"));
        assert!(!has(&e, "zidao", "知道"), "关掉平翘舌后 zi 不再等于 zhi");
        // n 和 r 都归到 l，但 n/r 本身不是一组
        e.set_fuzzy_groups(crate::syllable::fuzzy::ALL);
        assert!(!has(&e, "ranren", "男人"), "n 和 r 不该互相模糊");
        // 几个分组一起用：lan（n/l）+ leng（r/l、en/eng）
        assert!(has(&e, "lanleng", "男人"));
    }

    #[test]
    fn fuzzy_new_groups() {
        use crate::syllable::fuzzy;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "dong xi\t东西\t5000\nguang zhou\t广州\t5000\nxiang fa\t想法\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let has = |e: &Engine, input: &str, word: &str| {
            e.input(input)
                .iter()
                .any(|c| c.text == word && c.consumed == input.len())
        };
        // 默认：ian/iang、uan/uang 开，un/ong 不开
        assert!(has(&e, "guanzhou", "广州"));
        assert!(has(&e, "xianfa", "想法"));
        assert!(!has(&e, "dunxi", "东西"), "un/ong 默认不开");
        e.set_fuzzy_groups(fuzzy::UN);
        assert!(has(&e, "dunxi", "东西"));
        assert!(
            !has(&e, "guanzhou", "广州"),
            "关掉 uan/uang 后 guan 不再等于 guang"
        );
        // an/ang 和 ian/iang 分开：只开 an/ang 时 xian 不等于 xiang
        e.set_fuzzy_groups(fuzzy::AN);
        assert!(!has(&e, "xianfa", "想法"));
    }

    #[test]
    fn fuzzy_pair_groups() {
        use crate::syllable::fuzzy;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "huang se\t黄色\t5000\njun\t军\t5000\nzhong\t中\t5000\ndan\t单\t5000\nyun\t云\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        e.set_fuzzy_fallback(false);
        let has = |e: &Engine, input: &str, word: &str| {
            e.input(input)
                .iter()
                .any(|c| c.text == word && c.consumed == input.len())
        };
        // 只开另外十二组时都对不上（yun 是 ün：yun = yong 算 un = iong，不算 un = ong）
        let new_groups = fuzzy::AN_AI | fuzzy::HUANG_WANG | fuzzy::UN_IONG | fuzzy::ENG_ONG;
        e.set_fuzzy_groups(fuzzy::ALL & !new_groups);
        let pairs = [("wangse", "黄色"), ("jiong", "军"), ("zheng", "中"), ("dai", "单"), ("yong", "云")];
        for (input, word) in pairs {
            assert!(!has(&e, input, word), "{input} 不该出 {word}");
        }
        e.set_fuzzy_groups(fuzzy::HUANG_WANG);
        assert!(has(&e, "wangse", "黄色"));
        e.set_fuzzy_groups(fuzzy::UN_IONG);
        assert!(has(&e, "jiong", "军"));
        assert!(has(&e, "yong", "云"), "yun 是 ün，和 yong 是 un = iong，不是 un = ong");
        e.set_fuzzy_groups(fuzzy::ENG_ONG);
        assert!(has(&e, "zheng", "中"));
        e.set_fuzzy_groups(fuzzy::AN_AI);
        assert!(has(&e, "dai", "单"));
        // 和换声母的分组叠着用：zeng 换声母 z -> zh、换韵母 eng -> ong
        e.set_fuzzy_groups(fuzzy::ENG_ONG);
        assert!(!has(&e, "zeng", "中"));
        e.set_fuzzy_groups(fuzzy::ENG_ONG | fuzzy::ZH);
        assert!(has(&e, "zeng", "中"));
        // 整个音节换完还能再换韵母：wan -> wang -> huang
        e.set_fuzzy_groups(fuzzy::HUANG_WANG | fuzzy::AN);
        assert!(has(&e, "wanse", "黄色"));
    }

    /// #93：精确读音本身有词时（zong 有「总」，dan si 有「单丝」），模糊音的词也要列出来、
    /// 按频次和精确读音的词排在一起。
    fn fuzzy_rank_engine() -> Engine {
        engine(concat!(
            "zong\t总\t3000\n",
            "zong\t宗\t800\n",
            "zhong\t中\t20000\n",
            "si\t四\t3000\n",
            "si\t似\t2000\n",
            "shi\t是\t50000\n",
            "sou\t搜\t1000\n",
            "shou\t手\t8000\n",
            "dan\t单\t3000\n",
            "dan\t但\t5000\n",
            "dan si\t单丝\t5\n",
            "dan shi\t但是\t30000\n",
            "cu\t粗\t1000\n",
            "chu\t出\t8000\n",
            "lai\t来\t9000\n",
            "chu lai\t出来\t20000\n",
            "ji\t机\t5000\n",
            "sou ji\t搜集\t800\n",
            "shou ji\t手机\t20000\n",
        ))
    }

    fn position(e: &Engine, input: &str, word: &str) -> Option<usize> {
        e.input(input).iter().position(|c| c.text == word)
    }

    #[test]
    fn fuzzy_off_still_offers_common_word_when_exact_reading_is_junk() {
        // 模糊音关着：yingai 精确读音只能凑出「因 | 该」，按模糊音是「应该」，给出来排第一；
        // 精确读音本身有词时（dansi -> 单丝）不兜底
        let mut e = Engine::new(
            Arc::new(
                MemoryLexicon::from_tsv_str(concat!(
                    "yin\t因\t50000\n",
                    "gai\t该\t50000\n",
                    "ying gai\t应该\t5000000\n",
                    "dan si\t单丝\t5\n",
                    "dan shi\t但是\t3000000\n",
                ))
                .unwrap(),
            ),
            Arc::new(BigramLm::default()),
        );
        e.set_typo_correction(false);
        assert_eq!(position(&e, "yingai", "应该"), Some(0));
        assert_eq!(position(&e, "dansi", "但是"), None);
        e.set_fuzzy_fallback(false);
        assert_eq!(position(&e, "yingai", "应该"), None);
    }

    #[test]
    fn fuzzy_competes_with_exact_reading() {
        let mut e = fuzzy_rank_engine();
        e.set_typo_correction(false);
        e.set_fuzzy_fallback(false);
        // 关掉模糊音（也不兜底）时照旧只有精确读音（整串匹配）
        let full_pos = |e: &Engine, input: &str, word: &str| {
            e.input(input)
                .iter()
                .position(|c| c.text == word && c.consumed == input.len())
        };
        assert_eq!(full_pos(&e, "zong", "中"), None);
        assert_eq!(full_pos(&e, "si", "是"), None);
        assert_eq!(full_pos(&e, "dansi", "但是"), None);
        assert_eq!(full_pos(&e, "culai", "出来"), None);
        e.set_fuzzy(true);
        // 单音节：模糊音的字也列出来，常用的排在前面
        assert!(
            position(&e, "zong", "中").is_some_and(|p| p < 3),
            "zong 要有 中"
        );
        assert!(
            position(&e, "si", "是").is_some_and(|p| p < 3),
            "si 要有 是"
        );
        assert!(
            position(&e, "sou", "手").is_some_and(|p| p < 3),
            "sou 要有 手"
        );
        assert_eq!(e.input("zong")[0].text, "总", "差不多常用时精确读音在前");
        // 两个音节：常用词压过精确读音凑出来的冷门词
        assert_eq!(e.input("dansi")[0].text, "但是");
        assert_eq!(e.input("culai")[0].text, "出来");
        assert_eq!(e.input("souji")[0].text, "手机");
        // 精确读音的词还在
        assert!(position(&e, "dansi", "单丝").is_some());
        assert!(position(&e, "souji", "搜集").is_some());
    }

    #[test]
    fn fuzzy_competes_with_exact_reading_shuangpin() {
        use crate::shuangpin::Scheme;
        let mut e = fuzzy_rank_engine();
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Xiaohe);
        // 小鹤：zs = zong，sz = sou，si = si，culd = cu lai，djsi = dan si
        assert_eq!(position(&e, "zs", "中"), None);
        assert_eq!(position(&e, "djsi", "但是"), None);
        e.set_fuzzy(true);
        assert!(position(&e, "zs", "中").is_some_and(|p| p < 3));
        assert!(position(&e, "si", "是").is_some_and(|p| p < 3));
        assert!(position(&e, "sz", "手").is_some_and(|p| p < 3));
        assert_eq!(e.input("djsi")[0].text, "但是");
        assert_eq!(e.input("culd")[0].text, "出来");
        assert_eq!(e.input("szji")[0].text, "手机");
    }

    #[test]
    fn fuzzy_penalty_counts_each_rule() {
        // 用的模糊音越多扣得越多：dan shi 一处，dang shi 两处
        let mut e = engine("dan shi\t但是\t1000\ndang shi\t当时\t1000\n");
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let c = e.input("dansi");
        let at = |w: &str| c.iter().position(|x| x.text == w);
        assert!(at("但是").unwrap() < at("当时").unwrap());
        // 同一个音节里声母、韵母各算一处：san -> shan 一处，san -> shang 两处
        let mut e = engine("dai san\t带伞\t1000\ndai shan\t带山\t1000\ndai shang\t带上\t1000\n");
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let c = e.input("daisan");
        let at = |w: &str| c.iter().position(|x| x.text == w);
        assert!(at("带伞").unwrap() < at("带山").unwrap());
        assert!(at("带山").unwrap() < at("带上").unwrap());
    }

    #[test]
    fn fuzzy_groups_between_pairs() {
        use crate::syllable::{fuzzy, fuzzy_groups_between, id_of};
        let g = |a: &str, b: &str| fuzzy_groups_between(id_of(a).unwrap(), id_of(b).unwrap());
        assert_eq!(g("zhang", "zan"), Some(fuzzy::ZH | fuzzy::AN));
        assert_eq!(g("niang", "lian"), Some(fuzzy::NL | fuzzy::IAN));
        assert_eq!(g("guang", "guan"), Some(fuzzy::UAN));
        assert_eq!(g("dong", "dun"), Some(fuzzy::UN));
        assert_eq!(g("chong", "cun"), Some(fuzzy::CH | fuzzy::UN));
        assert_eq!(g("jiong", "jun"), Some(fuzzy::UN_IONG));
        assert_eq!(g("yong", "yun"), Some(fuzzy::UN_IONG), "yong 按 iong 算");
        assert_eq!(g("zheng", "zhong"), Some(fuzzy::ENG_ONG));
        assert_eq!(g("keng", "kong"), Some(fuzzy::ENG_ONG));
        assert_eq!(g("zeng", "zhong"), Some(fuzzy::ZH | fuzzy::ENG_ONG));
        assert_eq!(g("dai", "dan"), Some(fuzzy::AN_AI));
        assert_eq!(g("huang", "wang"), Some(fuzzy::HUANG_WANG));
        assert_eq!(g("wan", "huang"), Some(fuzzy::HUANG_WANG | fuzzy::AN));
        assert_eq!(g("wang", "huan"), Some(fuzzy::HUANG_WANG | fuzzy::UAN));
        // 韵母只能换一步：要换两步的不算
        assert_eq!(g("dai", "dang"), None);
        assert_eq!(g("zhen", "zhong"), None);
        assert_eq!(g("dun", "deng"), None);
        assert_eq!(g("wan", "huan"), None);
        assert_eq!(g("huang", "fang"), None, "uang 和 ang 不是一组");
        assert_eq!(g("ren", "leng"), Some(fuzzy::RL | fuzzy::EN));
        assert_eq!(g("nu", "ru"), None);
        assert_eq!(g("ying", "yin"), Some(fuzzy::IN));
        assert_eq!(g("shi", "shi"), Some(0));
    }

    #[test]
    fn shuangpin_input() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("zhong guo\t中国\t8000\nni hao\t你好\t10000\n").unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        assert!(
            !e.input("vsgo").iter().any(|c| c.text == "中国"),
            "默认全拼模式下 vsgo 不应命中"
        );
        e.set_shuangpin(true);
        assert!(
            e.input("vsgo").iter().any(|c| c.text == "中国"),
            "双拼 vsgo 应当命中 中国"
        );
        assert!(
            e.input("nihk").iter().any(|c| c.text == "你好"),
            "双拼 nihk 应当命中 你好"
        );
    }

    fn shuangpin_abbrev_engine(scheme: crate::shuangpin::Scheme) -> Engine {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(concat!(
                "shen me\t什么\t90000\n",
                "zhe ge\t这个\t80000\n",
                "zhong guo\t中国\t70000\n",
                "shi chang\t市场\t60000\n",
                "zeng\t增\t20000\n",
                "zeng\t曾\t10000\n",
                "zeng\t赠\t3000\n",
                "shi\t是\t100000\n",
                "shi\t时\t50000\n",
                "shi\t事\t40000\n",
                "shi\t实\t30000\n",
                "shi\t十\t20000\n",
                "shi\t使\t10000\n",
                "shi\t世\t9000\n",
            ))
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_max_candidates(100);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(scheme);
        e
    }

    #[test]
    fn shuangpin_abbrev_initials_only() {
        // #268：双拼里只打声母（简拼）。s m 在自然码、小鹤里都读不通（sian），整个当简拼
        use crate::shuangpin::Scheme;
        for scheme in [Scheme::Ziranma, Scheme::Xiaohe] {
            let mut e = shuangpin_abbrev_engine(scheme);
            let c = e.input("sm");
            assert_eq!(c[0].text, "什么", "{scheme:?} sm：{c:?}");
            assert_eq!(c[0].consumed, 2);
            // sh 也能用方案里的声母键 u 打
            assert_eq!(e.input("um")[0].text, "什么", "{scheme:?} um");
            assert_eq!(e.shuangpin_display("sm").as_deref(), Some("s'm"));
            // zg 两个方案里都是 zeng：双拼读出来的字排在前面，简拼的「中国」「这个」只往后加
            let c = e.input("zg");
            let at = |t: &str| c.iter().position(|x| x.text == t);
            assert_eq!(c[0].text, "增", "{scheme:?} zg：{c:?}");
            let guo = at("中国").unwrap_or_else(|| panic!("{scheme:?} zg 没有中国：{c:?}"));
            assert!(at("这个").is_some(), "{scheme:?} zg：{c:?}");
            for zeng in ["增", "曾", "赠"] {
                assert!(at(zeng).unwrap() < guo, "{scheme:?} zg：{zeng} 该在中国前面：{c:?}");
            }
            assert!(c.iter().all(|x| x.consumed == 2 || is_raw_candidate(x)), "{c:?}");
            // 加进来的带简拼的标记（和全拼的简拼一样，不变量检查、选过的提前都认它）
            assert!(c[guo].features.full_jianpin > 0.0, "{c:?}");
            // 关掉以后只有双拼的读法
            e.set_shuangpin_abbrev(false);
            assert!(!e.input("sm").iter().any(|x| x.text == "什么"));
            assert!(!e.input("zg").iter().any(|x| x.text == "中国"));
            assert_eq!(e.shuangpin_display("sm").as_deref(), Some("sm"));
        }
    }

    #[test]
    fn shuangpin_abbrev_keeps_the_typed_syllable_first() {
        // 小鹤 ui = shi，也是简拼 sh ch（市场）：shi 的前五个字一个不让，市场接在后面
        let e = shuangpin_abbrev_engine(crate::shuangpin::Scheme::Xiaohe);
        let c = e.input("ui");
        let texts: Vec<&str> = c.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(&texts[..5], &["是", "时", "事", "实", "十"], "{texts:?}");
        let market = texts.iter().position(|t| *t == "市场").expect("ui 有市场");
        assert!(market >= 5, "{texts:?}");
        for ch in ["使", "世"] {
            assert!(texts.contains(&ch), "shi 的字一个都不能少：{texts:?}");
        }
        // 自然码 vg = zheng，词库里没有 zheng 的字：简拼的整个排在前面（v = zh）
        let e = shuangpin_abbrev_engine(crate::shuangpin::Scheme::Ziranma);
        let c = e.input("vg");
        assert_eq!(c[0].text, "这个", "{c:?}");
        assert!(c.iter().take(2).any(|x| x.text == "中国"), "{c:?}");
        // zh 键只当 zh：不会拆成 z、h 两个音节
        assert!(c.iter().all(|x| x.pinyin.split_whitespace().count() <= 2), "{c:?}");
    }

    #[test]
    fn shuangpin_colliding_readings_rank_together() {
        use crate::shuangpin::Scheme;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "luo ji\t逻辑\t100000\nlian luo\t联络\t100000\n\
                 luo\t洛\t20000\nluo\t络\t30000\nlo\t咯\t5000\n\
                 ji\t机\t80000\njiu\t就\t90000\n\
                 lian\t连\t80000\nlian\t练\t60000\nlian\t脸\t50000\nlong\t龙\t70000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Ziranma);
        let texts = |input: &str| -> Vec<String> {
            e.input(input).into_iter().map(|c| c.text).collect()
        };
        // lo 和 luo 撞码：两个读法的候选要按分数一起排，luo 读法打全的「逻辑」不能被
        // lo 读法的长尾压在后面（#226）
        let loji = texts("loji");
        assert_eq!(loji.first().map(String::as_str), Some("逻辑"), "{loji:?}");
        // 配成对的 ji 已经打全，不能再补成 jiu：两个读法都会补出「咯就」「络就」这类硬凑词
        assert!(!loji.iter().any(|t| t.contains('就')), "{loji:?}");
        // lian 和 lo/luo 同理，不能让单字长尾把「联络」挤出候选
        let lmlo = texts("lmlo");
        assert_eq!(lmlo.first().map(String::as_str), Some("联络"), "{lmlo:?}");
    }

    fn shuangpin_collision_engine() -> Engine {
        use crate::shuangpin::Scheme;
        let mut e = engine(concat!(
            "luo ji\t逻辑\t100000\n",
            "luo ji\t落籍\t10\n",
            "luo\t落\t40000\n",
            "luo\t罗\t30000\n",
            "luo\t络\t20000\n",
            "lo\t咯\t5000\n",
            "ji\t机\t80000\n",
            "ji\t几\t60000\n",
        ));
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Ziranma);
        e.set_max_candidates(300);
        e
    }

    #[test]
    fn shuangpin_collision_keeps_learned_word_first() {
        // 两种读法合并以后照样走「选过的提前」：不能再按分数重排，把选过的冷门词又压回去
        let e = shuangpin_collision_engine();
        let t0 = 1_000_000;
        assert_eq!(e.input_at("loji", t0)[0].text, "逻辑");
        e.record_selection_at("落籍", t0 + 1);
        e.record_selection_at("落籍", t0 + 2);
        let texts: Vec<String> = e.input_at("loji", t0 + 10).into_iter().map(|c| c.text).collect();
        assert_eq!(texts[0], "落籍", "{texts:?}");
        // 冷门读法（lo）的单字选过也一样，至少排到第二
        let before: Vec<String> = e.input_at("lo", t0 + 3).into_iter().map(|c| c.text).collect();
        assert!(before.iter().position(|t| t == "咯") > Some(1), "{before:?}");
        e.record_selection_at("咯", t0 + 3);
        e.record_selection_at("咯", t0 + 4);
        let texts: Vec<String> = e.input_at("lo", t0 + 10).into_iter().map(|c| c.text).collect();
        assert!(texts[..2].iter().any(|t| t == "咯"), "{texts:?}");
    }

    #[test]
    fn shuangpin_collision_keeps_more_candidates_tail() {
        // 合并发生在排位置之前：翻页长尾（第一个音节的单字）不被截掉，也不按分数插到整词中间
        let e = shuangpin_collision_engine();
        let cands = e.input("loji");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts[0], "逻辑", "{texts:?}");
        let heads: Vec<usize> = (0..cands.len()).filter(|&i| cands[i].consumed < 4).collect();
        for ch in ["落", "罗", "络"] {
            let at = texts.iter().position(|t| *t == ch);
            assert!(at.is_some_and(|i| cands[i].consumed == 2), "{ch}: {texts:?}");
        }
        // 句首的单字都排在用完整个输入的候选后面
        let first_head = heads[0];
        assert!(
            cands[first_head..].iter().all(|c| c.consumed < 4),
            "{texts:?}"
        );
    }

    #[test]
    fn shuangpin_prefix_and_trailing_key() {
        use crate::shuangpin::Scheme;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "zhong guo\t中国\t8000\nren\t人\t9000\nzhong guo ren\t中国人\t3000\n\
                 ni hao\t你好\t10000\nni\t你\t9000\nhao\t好\t9000\nzhong\t中\t9000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);
        // 自然码 vs go rf：句首词「中」用掉前 2 个键
        let c = e.input("vsgorf");
        assert!(
            c.iter().any(|x| x.text == "中国人" && x.consumed == 6),
            "{c:?}"
        );
        assert!(c.iter().any(|x| x.text == "中" && x.consumed == 2), "{c:?}");
        // 句首词「你好」用掉前 4 个键（隔音符也算进去）
        let c = e.input("ni'hkvs");
        assert!(
            c.iter().any(|x| x.text == "你好" && x.consumed == 5),
            "{c:?}"
        );
        // 最后单一个键当声母
        assert!(e.input("vsg").iter().any(|x| x.text == "中国"));
        assert_eq!(e.shuangpin_display("vsgo").as_deref(), Some("zhong'guo"));
        // 换成小鹤：hao 是 hc
        e.set_shuangpin_scheme(Scheme::Xiaohe);
        assert!(e.input("nihc").iter().any(|x| x.text == "你好"));
        // 学习时传进来的拼音是全拼
        assert!(e.input("nihk").iter().all(|x| x.text != "你好"));
    }

    #[test]
    fn shuangpin_preserves_decoded_syllables() {
        use crate::shuangpin::{encode, SCHEMES};
        let mut e = engine(concat!(
            "xi an\t西安\t900000\n",
            "xian\t先\t30000\n",
            "li a\t里阿\t900000\n",
            "lia\t俩\t30000\n",
            "che chuang ce\t车窗测\t30000\n",
            "che chu ang ce\t撤出昂测\t900000\n",
        ));
        e.set_shuangpin(true);
        for scheme in SCHEMES {
            e.set_shuangpin_scheme(scheme);
            let keys = |pinyin: &str| -> String {
                pinyin
                    .split_whitespace()
                    .flat_map(|s| encode(scheme, s)[0])
                    .map(char::from)
                    .collect()
            };
            for (reading, expected, rejected) in [
                ("xi an", "西安", "先"),
                ("xian", "先", "西安"),
                ("li a", "里阿", "俩"),
                ("lia", "俩", "里阿"),
                ("che chuang ce", "车窗测", "撤出昂测"),
            ] {
                let input = keys(reading);
                let candidates = e.input(&input);
                assert!(
                    candidates.iter().any(|c| c.text == expected && c.consumed == input.len()),
                    "{scheme:?} {input}: {candidates:?}"
                );
                assert!(
                    candidates.iter().all(|c| c.text != rejected),
                    "{scheme:?} {input}: {candidates:?}"
                );
            }
        }
    }

    #[test]
    fn shuangpin_completed_syllable_does_not_expand() {
        // 来自 #265（Kxuan）：pre-release 上已经由别的改动修好，留着测试防回退
        // 双拼每个音节固定两个键：打满的音节就是完整的，不能再当「没打完」去补全。
        // whlo（自然码）= wang'luo，l+o 同时是 luo 和 lo；以前第一个变体 wang'lo 又把
        // lou、long 当补全放到了最前面（望楼、王龙），wang'luo 的词反而排到后面。
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(concat!(
                "wang luo\t网络\t9000\n",
                "wang luo\t网罗\t8000\n",
                "wang lou\t望楼\t7000\n",
                "wang long\t王龙\t6000\n",
                "wang lo\t望咯\t5000\n",
                "shuan guo\t涮锅\t4000\n",
                "zhong guo\t中国\t8000\n",
            ))
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);

        let c = e.input("whlo");
        assert_eq!(c[0].text, "网络", "{c:?}");
        assert!(
            c.iter().all(|x| x.pinyin != "wang lou" && x.pinyin != "wang long"),
            "打满的音节不该补全出 lou/long：{c:?}"
        );
        // 重码的另一种读法（wang'lo 语气词）仍然查得到
        assert!(c.iter().any(|x| x.pinyin == "wang lo"), "{c:?}");

        // ud = shuang：不该补全成 shuan'guo（涮锅）
        assert!(
            e.input("ud").iter().all(|x| x.pinyin != "shuan guo"),
            "ud 不该补全出 shuan guo"
        );

        // 最后单一个键仍是没打完的声母：补全照常（vsg = zhong'g -> 中国）
        assert!(e.input("vsg").iter().any(|x| x.text == "中国"));
    }

    #[test]
    fn english_input_yields_raw_candidate() {
        let e = default_engine();
        let c = e.input("hello");
        assert_eq!(c.first().map(|x| x.text.as_str()), Some("hello"));
        assert!(c.iter().any(|x| x.text == "hello"));

        // 原始大小写要保留
        let c = e.input("Hello");
        assert_eq!(c[0].text, "Hello");

        // 只有未登录兜底时，原始串排最前
        let c = e.input("ok");
        assert_eq!(
            c[0].text,
            "ok",
            "{:?}",
            c.iter().map(|x| &x.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn known_english_word_beats_typo_corrected_chinese() {
        let e = engine(concat!(
            "he\t和\t9000\n",
            "lo\t咯\t500\n",
            "she\t设\t5000\n",
            "shen\t神\t9000\n",
            "ni hao\t你好\t100000\n",
        ));
        assert_eq!(
            e.load_english_str("hello\thello\nshe\tshe\nGitHub\tGitHub\nJanuary\tJan\n"),
            3
        );
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };

        // 中文只能靠纠错凑出来时，已知英文词排第一
        assert_eq!(texts("hello")[0], "hello");
        // 全小写输入用词表里的写法，自己打了大写就照原样
        assert_eq!(texts("github")[0], "GitHub");
        assert_eq!(texts("Github")[0], "Github");
        // 本身就是完整拼音的英文词，中文在前，英文排第 6（候选不足时排最后）
        let she = texts("she");
        let pos = she.iter().position(|t| t == "she").expect("应当有 she");
        assert!(pos == 5 || (pos >= 1 && pos == she.len() - 1), "{she:?}");
        // 缩写编码（Jan -> January）不当作英文词
        assert!(!texts("jan").iter().any(|t| t == "January"));
    }

    #[test]
    fn explicit_uppercase_unknown_word_comes_first() {
        // Verah 不是词表里的词：ve'ra'h 只能靠两处纠错凑成「个大和」。打了大写就是想要原样上屏
        let e = engine("ge\t个\t1000\nda\t大\t1000\nhe\t和\t1000\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(texts("Verah")[0], "Verah", "{:?}", texts("Verah"));
        // 没打大写时按原来的规则（纠了两处错的中文排第一）
        assert_eq!(texts("verah")[0], "个大和", "{:?}", texts("verah"));
        // 完整的拼音词不受影响（Nihao 还是要「你好」）
        let pinyin = engine("ni hao\t你好\t100000\n");
        let pinyin_texts =
            |input: &str| -> Vec<String> { pinyin.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(
            pinyin_texts("Nihao")[0],
            "你好",
            "{:?}",
            pinyin_texts("Nihao")
        );
    }

    #[test]
    fn selected_english_original_is_learned_after_threshold() {
        let e = engine("ge\t个\t1000\nda\t大\t1000\nhe\t和\t1000\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(e.learned_english("verah"), None, "未选过前不收");
        assert_eq!(texts("verah")[0], "个大和");

        // 从候选框显式选 1 次（含大写/非拼音长词）即收下
        let now = now_ms();
        e.record_english_selection_at("Verah", now);
        assert_eq!(e.learned_english("verah").as_deref(), Some("Verah"));
        // 小写输入还原成学到的写法并排第一，纠错凑出来的中文不再出现
        assert_eq!(texts("verah"), ["Verah"], "{:?}", texts("verah"));
        assert_eq!(texts("Verah")[0], "Verah");

        // 右键菜单据此给「忘掉这个词」：选过的英文原串能忘，没选过的不给
        assert!(e.can_forget("Verah") && !e.can_forget("Zoey"));
        // 忘掉以后回到没学过的样子
        assert!(e.forget_word("Verah"));
        assert!(!e.can_forget("Verah"));
        assert_eq!(e.learned_english("verah"), None);
        assert_eq!(texts("verah")[0], "个大和");
    }

    #[test]
    fn english_merge_keeps_the_newer_selection() {
        // Windows 上每个应用进程各有一个引擎，存盘前会把别的进程的 history.tsv 读进来合并
        let dir = std::env::temp_dir().join(format!("wowtype-english-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        let now = now_ms();

        // 文件里的更晚：合并进来并保留更新写法
        let old = engine("ge\t个\t1000\n");
        old.record_english_selection_at("verah", now - 120_000);
        let newer = engine("ge\t个\t1000\n");
        newer.record_english_selection_at("Verah", now);
        newer.save_history(&path).unwrap();
        old.load_history(&path).unwrap();
        assert_eq!(old.learned_english("verah").as_deref(), Some("Verah"));
        std::fs::remove_file(&path).unwrap();

        // 内存里的更晚：不被文件里旧的写法盖回去
        let stale = engine("ge\t个\t1000\n");
        stale.record_english_selection_at("verah", now - 120_000);
        stale.save_history(&path).unwrap();
        let fresh = engine("ge\t个\t1000\n");
        fresh.record_english_selection_at("Verah", now);
        fresh.load_history(&path).unwrap();
        assert_eq!(fresh.learned_english("verah").as_deref(), Some("Verah"), "内存里更晚的算数");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_style_raw_letters_are_not_learned() {
        // 没有从候选框里选（回车上屏）时不经 record_english_selection：
        // 这里验证引擎只认显式调用，原始串长度/字符不合适也不收
        let e = default_engine();
        assert_eq!(e.record_english_selection_at("a", 1), 0.0);
        assert_eq!(e.record_english_selection_at("密码1", 1), 0.0);
        assert_eq!(e.record_english_selection_at("hunter2", 1), 0.0);
        assert_eq!(e.learned_english("hunter2"), None);
    }

    #[test]
    fn english_word_beats_chinese_sentence_made_of_abbreviations() {
        // ok -> 哦 | 可（o + k）是两个词硬凑的；bug -> 不过（bu + g）是一个词还没打完
        let e = engine("o\t哦\t900000\nke\t可\t900000\nbu guo\t不过\t500000\nbu\t不\t1000000\n");
        e.load_english_str("ok\nbug\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(texts("ok").first().map(String::as_str), Some("ok"), "{:?}", texts("ok"));
        let bug = texts("bug");
        assert_eq!(bug.first().map(String::as_str), Some("不过"), "{bug:?}");
        assert_eq!(bug.get(1).map(String::as_str), Some("bug"), "{bug:?}");
    }

    #[test]
    fn junk_sentence_does_not_follow_a_clear_word() {
        // 你好比「泥 | 好」高得多：硬凑的整句不占第二位；英文词后面不出两处纠错硬解的中文
        let e = engine("ni hao\t你好\t1000000\nni\t泥\t10000\nhao\t好\t100000\n");
        let texts: Vec<String> = e.input("nihao").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("你好"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "泥好"), "{texts:?}");
    }

    #[test]
    fn swapped_keys_beat_a_wrong_key() {
        // meiyuo：两键按反是「没有」，按错一个键（y 当 g）是「美国」；美国词频高一些，
        // 但打反比按错常见，没有排第一
        let e = engine("mei you\t没有\t500000\nmei guo\t美国\t900000\n");
        let texts: Vec<String> = e.input("meiyuo").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("没有"), "{texts:?}");
    }

    #[test]
    fn one_typo_word_follows_a_sentence_of_single_characters() {
        // tianqu：第一名「天 | 去」是两个单字硬凑的，纠一处错（u 当 i）就是「天气」，排第二
        let e = engine("tian\t天\t100000\nqu\t去\t100000\ntian qi\t天气\t1000000\n");
        let texts: Vec<String> = e.input("tianqu").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("天去"), "{texts:?}");
        assert_eq!(texts.get(1).map(String::as_str), Some("天气"), "{texts:?}");
    }

    #[test]
    fn exact_word_is_not_overridden_by_completion_or_typo() {
        // 重点的词频比种地高 20 倍，补全（zhongdi -> zhong dian）的分数会比精确词高
        let e = engine(concat!(
            "zhong dian\t重点\t500988\n",
            "zhong di\t种地\t25085\n",
            "zhong\t中\t900000\n",
            "di\t地\t800000\n",
            "ka\t卡\t402256\n",
            "kan\t看\t1500000\n",
            "zhong guo\t中国\t500000\n",
            "gu\t骨\t90000\n",
            "shi\t是\t9000000\n",
            "dan\t但\t900000\n",
            "shi dan\t实弹\t3175\n",
            "shi dang\t适当\t300000\n",
            "ta\t他\t3000000\n",
            "ta me\t他么\t333\n",
            "ta men\t他们\t3000000\n",
        ));
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        let zhongdi = texts("zhongdi");
        assert_eq!(zhongdi[0], "种地", "{zhongdi:?}");
        assert!(
            zhongdi.iter().any(|t| t == "重点"),
            "补全仍然在候选里：{zhongdi:?}"
        );
        assert_eq!(texts("ka")[0], "卡");
        // 整个输入是一个词时，单字凑出来的（是 | 但）也不能压过它
        assert_eq!(texts("shidan")[0], "实弹");
        // 精确结果只是单字拼凑（中 | 骨）时用户多半没打完，补全照常排第一
        assert_eq!(texts("zhonggu")[0], "中国");
        // 生僻词（词频低于下限）不受保护
        assert_eq!(texts("tame")[0], "他们");
    }

    #[test]
    fn prefix_candidates_do_not_split_a_syllable() {
        let mut e = engine(concat!(
            "dan\t但\t900000\n",
            "da\t大\t900000\n",
            "de\t的\t900000\n",
            "ni hao\t你好\t100000\n",
            "ni\t你\t900000\n",
            "na\t那\t800000\n",
            "zhong guo\t中国\t500000\n",
        ));
        e.set_max_candidates(30);
        // 逐级递减拆分直到单字母：dan -> 但(3) -> 大(2) -> 的(1)
        let dan = e.input("dan");
        assert_eq!(dan[0].text, "但");
        assert_eq!(dan[0].consumed, 3);
        let da_pos = dan.iter().position(|c| c.text == "大").expect("应包含次级子音节 大(da)");
        assert_eq!(dan[da_pos].consumed, 2);
        let de_pos = dan.iter().position(|c| c.text == "的").expect("应包含末级单字母 的(d)");
        assert_eq!(dan[de_pos].consumed, 1);
        assert!(da_pos < de_pos);

        let long = e.input("nihaozhongguo");
        assert_eq!(long[0].text, "你好中国");
        assert_eq!(long[0].consumed, "nihaozhongguo".len());
        let head = long
            .iter()
            .position(|c| c.text == "你好")
            .expect("应当有句首词 你好");
        let single_ni = long
            .iter()
            .position(|c| c.text == "你")
            .expect("应当有首音节单字 你");
        let single_n = long
            .iter()
            .position(|c| c.text == "那")
            .expect("应当有末级单字母 那(n)");
        assert!(head < single_ni && single_ni < single_n);
        assert_eq!(long[single_n].consumed, 1);
        assert!(long.len() <= e.config().max_candidates.max(1));
    }

    /// 句首候选用掉的输入必须正好是它自己的拼音：带隔音符、双拼都一样。
    #[test]
    fn head_candidates_consume_exactly_their_own_pinyin() {
        let tsv = concat!(
            "xi an\t西安\t500000\n",
            "shi\t市\t900000\n",
            "ji chang\t机场\t500000\n",
            "xi\t西\t400\n",
            "an\t安\t300\n",
            "ji\t机\t300\n",
            "chang\t场\t300\n",
            "wo men\t我们\t900000\n",
            "de\t的\t900000\n",
            "wo\t我\t900000\n",
            "xi huan\t喜欢\t500000\n",
        );
        let mut e = engine(tsv);
        e.set_max_candidates(60);
        for input in ["xianshijichang", "xi'an'shi'ji'chang", "xi'anshi'jichang"] {
            let list = e.input(input);
            let heads: Vec<&Candidate> = list.iter().filter(|c| c.consumed < input.len()).collect();
            assert!(heads.iter().any(|c| c.text == "西安市"), "{input}: 缺句首候选 西安市");
            assert!(heads.iter().any(|c| c.text == "西安"), "{input}: 缺句首词 西安");
            for c in heads {
                let used = input[..c.consumed].replace('\'', "");
                if used.len() == 1 && c.features.full_jianpin > 0.0 {
                    assert!(
                        c.pinyin.starts_with(&used),
                        "{input}: 单字母候选 {} ({}) 不以 {used} 开头",
                        c.text,
                        c.pinyin
                    );
                } else {
                    assert_eq!(used, c.pinyin.replace(' ', ""), "{input}: {} 用掉了 {used}", c.text);
                }
            }
        }
        // 小鹤双拼：每个音节两个键，解码出来的全拼音节之间都有隔音符
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(crate::shuangpin::Scheme::Xiaohe);
        let input = "womfdewoxihr";
        let list = e.input(input);
        assert_eq!(list[0].text, "我们的我喜欢");
        let heads: Vec<&Candidate> = list.iter().filter(|c| c.consumed < input.len()).collect();
        assert!(heads.iter().any(|c| c.text == "我们"), "缺句首词 我们");
        for c in heads {
            assert_eq!(
                c.consumed,
                2 * c.pinyin.split_whitespace().count(),
                "{} 用掉了 {:?}",
                c.text,
                &input[..c.consumed]
            );
        }
    }

    /// 换一种切法才对得上的长词（jieran 切成 ji er an 的「己二胺」）不能压过自然切法的常用词（截然）。
    #[test]
    fn long_word_from_another_split_does_not_beat_common_word() {
        let mut e = engine(concat!(
            "jie ran\t截然\t52375\n",
            "jie\t介\t90000\n",
            "ran\t然\t900000\n",
            "ji er an\t己二胺\t760\n",
            "ji\t几\t900000\n",
            "er\t二\t900000\n",
            "an\t安\t900000\n",
        ));
        e.set_max_candidates(100);
        let list: Vec<String> = e.input("jieran").into_iter().map(|c| c.text).collect();
        assert_eq!(list[0], "截然", "{list:?}");
        let at = |w: &str| list.iter().position(|t| t == w);
        assert!(at("己二胺") > at("截然"), "{list:?}");
    }

    /// 双拼的音节边界由键对定死：句首词用掉的键数必须是音节数的两倍，不出换切法的词
    /// （ie il ce = che chuang ce，「撤出」che chu 只用掉 ie 两个键，选了会多上屏一个字）。
    #[test]
    fn shuangpin_heads_never_resplit_syllables() {
        let mut e = engine(concat!(
            "che\t车\t900000\n",
            "che\t撤\t90000\n",
            "chuang\t窗\t900000\n",
            "ce\t测\t900000\n",
            "che chu\t撤出\t50000\n",
            "chu\t出\t900000\n",
            "chuang ce\t窗测\t10\n",
        ));
        e.set_max_candidates(200);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(crate::shuangpin::Scheme::Xiaohe);
        let input = "ieilce";
        for c in e.input(input).iter().filter(|c| c.consumed < input.len()) {
            assert_eq!(
                c.consumed,
                2 * c.pinyin.split_whitespace().count(),
                "{} [{}] 用掉了 {:?}",
                c.text,
                c.pinyin,
                &input[..c.consumed]
            );
        }
    }

    /// 整个输入对得上的词库词（同音词）全部排在句首词和单字前面，不受束搜索名额限制。
    #[test]
    fn exact_homophones_come_before_head_candidates() {
        let mut tsv = String::from("tong\t同\t900000\ntong\t通\t800000\nde\t的\t9000000\n");
        for i in 0..60 {
            tsv.push_str(&format!("tong de\t同音{i}\t{}\n", 5000 - i));
        }
        // 纠错能凑出来的高频词（t 和 y 相邻）：以前它们占掉名额，把上面的词挤到单字后面
        for i in 0..40 {
            tsv.push_str(&format!("yong de\t用的{i}\t{}\n", 900000 - i));
        }
        let mut e = engine(&tsv);
        e.set_max_candidates(300);
        let input = "tongde";
        let list = e.input(input);
        let first_head = list
            .iter()
            .position(|c| c.consumed < input.len())
            .expect("应当有句首的单字");
        for i in 0..60 {
            let word = format!("同音{i}");
            let at = list.iter().position(|c| c.text == word);
            assert!(
                at.is_some_and(|at| at < first_head),
                "{word} 在第 {at:?} 位，第一个单字在第 {first_head} 位"
            );
        }
        // 上限小的时候同音词也优先留下，不是先留单字
        e.set_max_candidates(20);
        let list = e.input(input);
        assert!(list.len() <= 20);
        assert!(list.iter().filter(|c| c.text.starts_with("同音")).count() >= 15, "{list:?}");
    }

    /// 三个音节以上、整个输入正好是一个词库词：排在几个词拼出来的候选前面，不看词频。
    #[test]
    fn long_exact_word_beats_stitched_sentence() {
        let e = engine(concat!(
            "qi dong\t启动\t500000\n",
            "qi\t其\t900000\n",
            "qi\t器\t5000\n",
            "dong\t动\t50000\n",
            "qi dong qi\t启动器\t100\n",
        ));
        let list = e.input("qidongqi");
        assert_eq!(list[0].text, "启动器", "{:?}", list.iter().map(|c| &c.text).collect::<Vec<_>>());
        assert!(list.iter().any(|c| c.text == "启动其"));
    }

    #[test]
    fn later_pages_list_every_homophone_and_head_word() {
        let mut tsv = String::new();
        for i in 0..40 {
            tsv.push_str(&format!("shi\t字{i}\t{}\n", 1000 - i));
        }
        tsv.push_str("shi jie\t世界\t9000\nshi jie\t视界\t50\njie\t界\t500\n");
        let mut e = engine(&tsv);
        e.set_max_candidates(300);
        let one: Vec<String> = e.input("shi").into_iter().map(|c| c.text).collect();
        for i in 0..40 {
            assert!(one.contains(&format!("字{i}")), "缺 字{i}: {one:?}");
        }
        let two = e.input("shijie");
        assert_eq!(two[0].text, "世界");
        let texts: Vec<&str> = two.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"视界"), "{texts:?}");
        // 翻到后面能选第一个音节的任意一个字，只用掉 shi
        let head = two.iter().find(|c| c.text == "字39").expect("单字在后面");
        assert_eq!(head.consumed, 3);

        let mut off = engine(&tsv);
        off.set_max_candidates(300);
        off.config.write().unwrap().more_candidates = false;
        assert!(off.input("shi").len() < 40);
    }

    #[test]
    fn raw_candidate_survives_a_full_list() {
        let mut e = engine(concat!(
            "he\t和\t9000\nhe\t何\t8000\nhe\t合\t7000\n",
            "lo\t咯\t500\nluo\t落\t400\n",
        ));
        e.set_max_candidates(3);
        // hrlo 不是拼音（r 是 e 的邻键），中文全靠纠错，列表还是满的
        let c = e.input("hrlo");
        assert!(
            c.iter().any(|x| x.text == "hrlo"),
            "原始串不该被截掉: {:?}",
            c.iter().map(|x| &x.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn full_pinyin_does_not_add_raw_candidate() {
        let e = default_engine();
        let list = e.input("nihao");
        // 完整拼音中文稳居首位，同时候选栏提供英文原串供主动点选学习
        assert_eq!(list[0].text, "你好");
        assert!(
            list.iter().any(|c| c.text == "nihao"),
            "候选栏应提供英文原串选项：{:?}",
            list.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn english_prefix_and_mixed_cn_en_candidates() {
        let mut e = engine(concat!(
            "shou ji\t手机\t500000\n",
            "ban\t版\t500000\n",
            "mo xing\t模型\t500000\n",
            "ai\t爱\t500000\n",
            "wo yong\t我用\t500000\n",
            "zhe ge\t这个\t500000\n",
            "jie kou\t接口\t500000\n",
            "cang ku\t仓库\t500000\n",
            "mi ma\t密码\t500000\n",
            "shu ru fa\t输入法\t500000\n",
            "ni hao\t你好\t500000\n",
            "zhong guo\t中国\t500000\n",
        ));
        e.set_max_candidates(30);
        e.load_english_str("GitHub\tgithub\nPython\tpython\niPhone\tiphone\nDocker\tdocker\n");

        // 1. 英文前缀补全
        let gith: Vec<String> = e.input("gith").into_iter().map(|c| c.text).collect();
        assert!(gith.iter().any(|t| t == "GitHub"), "gith 应补全 GitHub: {gith:?}");

        // 2. 用户学 1 次即可前缀补全与混排
        e.record_english_selection("EchoIME");
        let echoi: Vec<String> = e.input("echoi").into_iter().map(|c| c.text).collect();
        assert!(echoi.iter().any(|t| t == "EchoIME"), "echoi 应补全 EchoIME: {echoi:?}");
        let echo_mix: Vec<String> = e.input("echoimeshurufa").into_iter().map(|c| c.text).collect();
        assert_eq!(echo_mix.first().map(String::as_str), Some("EchoIME输入法"), "{echo_mix:?}");

        // 3. EN+ZH / ZH+EN / ZH+EN+ZH 中英混排
        assert_eq!(e.input("iphoneshouji")[0].text, "iPhone手机");
        assert_eq!(e.input("iosban")[0].text, "iOS版");
        assert_eq!(e.input("woyongpython")[0].text, "我用Python");
        assert_eq!(e.input("zhegeapijiekou")[0].text, "这个API接口");
        assert_eq!(e.input("wifimima")[0].text, "WiFi密码");
        assert_eq!(e.input("githubcangku")[0].text, "GitHub仓库");

        // 4. aimoxing 同时是合法拼音（爱模型），中文首位 + AI模型紧随其后
        let ai_mix: Vec<String> = e.input("aimoxing").into_iter().map(|c| c.text).collect();
        assert_eq!(ai_mix[0], "爱模型", "{ai_mix:?}");
        assert!(ai_mix[..3].iter().any(|t| t == "AI模型"), "{ai_mix:?}");

        // 5. 纯中文整句不被误切为中英混排
        let zh: Vec<String> = e.input("nihaozhongguo").into_iter().map(|c| c.text).collect();
        assert_eq!(zh[0], "你好中国", "{zh:?}");
    }

    #[test]
    fn multi_segment_uppercase_alnum_prefix_and_relaxed_mixed_cn_en() {
        let mut e = engine(concat!(
            "yong\t用\t500000\n",
            "bu shu\t部署\t500000\n",
            "wo yong\t我用\t500000\n",
            "wo zai yong\t我在用\t500000\n",
            "ce shi\t测试\t500000\n",
            "kan\t看\t500000\n",
            "ma\t吗\t500000\n",
            "zhe ge\t这个\t500000\n",
            "you hua\t优化\t500000\n",
            "ni hao\t你好\t500000\n",
        ));
        e.set_max_candidates(30);
        e.load_english_str("GitHub\tgithub\nPython\tpython\nDocker\tdocker\n");

        // 1. 多段中英混排：用Docker部署Python
        let multi: Vec<String> = e
            .input("yongdockerbushupython")
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(multi.first().map(String::as_str), Some("用Docker部署Python"), "{multi:?}");

        // 2. 显式大写锚点（词典外驼峰名与全大写缩写）
        let camel: Vec<String> = e
            .input("woyongMyAppceshi")
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(camel.first().map(String::as_str), Some("我用MyApp测试"), "{camel:?}");
        let abbr: Vec<String> = e.input("kanPRma").into_iter().map(|c| c.text).collect();
        assert_eq!(abbr.first().map(String::as_str), Some("看PR吗"), "{abbr:?}");

        // 3. 句首误按 Shift 打纯拼音（Nihao）不误拆，仍优先出「你好」
        let shift_zh: Vec<String> = e.input("Nihao").into_iter().map(|c| c.text).collect();
        assert_eq!(shift_zh.first().map(String::as_str), Some("你好"), "{shift_zh:?}");

        // 4. 含数字科技缩写混排（K8s）
        let k8s: Vec<String> = e.input("yongk8sbushu").into_iter().map(|c| c.text).collect();
        assert_eq!(k8s.first().map(String::as_str), Some("用K8s部署"), "{k8s:?}");

        // 5. 末尾英文前缀补全混排（wozaiyonggith -> 我在用GitHub）
        let prefix_mix: Vec<String> = e
            .input("wozaiyonggith")
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(prefix_mix.first().map(String::as_str), Some("我在用GitHub"), "{prefix_mix:?}");

        // 6. 宽松中文段回退（简拼：zhegeapiyh -> 这个API优化）
        let relaxed: Vec<String> = e
            .input("zhegeapiyh")
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(relaxed.first().map(String::as_str), Some("这个API优化"), "{relaxed:?}");
    }

    #[test]
    fn mixed_cn_en_does_not_misplit_initial_shift_chinese_or_known_english() {
        let mut e = engine(concat!(
            "wo men\t我们\t500000\n",
            "zhe ge\t这个\t500000\n",
            "en\t嗯\t500000\n",
            "e\t额\t500000\n",
            "na me\t那么\t500000\n",
        ));
        e.set_max_candidates(30);
        e.load_english_str("filename\tfilename\nfile\tfile\n");

        let women: Vec<String> = e.input("Women").into_iter().map(|c| c.text).collect();
        assert_eq!(women.first().map(String::as_str), Some("我们"), "{women:?}");
        assert!(!women.iter().any(|t| t.contains("Wom嗯")), "{women:?}");

        let zhege: Vec<String> = e.input("Zhege").into_iter().map(|c| c.text).collect();
        assert_eq!(zhege.first().map(String::as_str), Some("这个"), "{zhege:?}");
        assert!(!zhege.iter().any(|t| t.contains("Zheg额")), "{zhege:?}");

        let fname: Vec<String> = e.input("Filename").into_iter().map(|c| c.text).collect();
        assert_eq!(fname.first().map(String::as_str), Some("Filename"), "{fname:?}");
        assert!(!fname.iter().any(|t| t.contains("那么")), "{fname:?}");
    }

    #[test]
    fn long_sentence_fast_path_preserves_typo_correction_on_fragmented_typos() {
        let mut e = engine(concat!(
            "wo xiang\t我想\t500000\n",
            "chi\t吃\t500000\n",
            "mian bao\t面包\t500000\n",
            "min\t民\t200000\n",
            "bao\t包\t200000\n",
            "jin tian\t今天\t500000\n",
            "suo yi\t所以\t850000\n",
            "sou\t搜\t8000\n",
            "yi\t一\t50000\n",
            "mei you\t没有\t900000\n",
            "mie\t灭\t5000\n",
            "you\t有\t50000\n",
        ));
        e.set_max_candidates(30);
        // minbao 虽可精确切为 min'bao（民包），但构成连续单字碎拼，不能走快路径跳过「面包」音节内漏字纠错
        let bread: Vec<String> = e.input("woxiangchiminbao").into_iter().map(|c| c.text).collect();
        assert!(bread.iter().any(|t| t == "我想吃面包"), "长句音节内漏字纠错不能被快路径跳过: {bread:?}");
        // souyi / mieyou 虽可精确切为散字，但含连续单字，不能跳过高频整词对调纠错
        let so_word: Vec<String> = e.input("jintiansouyi").into_iter().map(|c| c.text).collect();
        assert!(so_word.iter().any(|t| t == "今天所以"), "长句对调纠错不能被快路径跳过: {so_word:?}");
        let none_word: Vec<String> = e.input("woxiangmieyou").into_iter().map(|c| c.text).collect();
        assert!(none_word.iter().any(|t| t == "我想没有"), "长句对调纠错不能被快路径跳过: {none_word:?}");
    }

    #[test]
    fn mixed_cn_en_does_not_hijack_jianpin_and_english_learning_decays() {
        let mut e = engine(concat!(
            "wo\t我\t900000\n",
            "jiu shi\t就是\t800000\n",
            "ni\t你\t900000\n",
            "peng you\t朋友\t800000\n",
            "zhe ge\t这个\t900000\n",
            "cai dan\t菜单\t600000\n",
            "shuo shi hua\t说实话\t700000\n",
            "wo xiang\t我想\t800000\n",
            "chi rou\t吃肉\t600000\n",
            "min\t民\t500000\n",
            "ming\t明\t500000\n",
            "de\t的\t900000\n",
            "di\t地\t500000\n",
        ));
        e.set_max_candidates(30);
        e.load_english_str("Chrome\tchrome\nDocker\tdocker\nPython\tpython\n");

        // 1. 全小写 2 字母纯辅音缩写（js/py/cd）不抢混简拼首位；显式大写（woJS）仍可置顶
        assert_eq!(e.input("wojs")[0].text, "我就是");
        assert_eq!(e.input("nipy")[0].text, "你朋友");
        assert_eq!(e.input("zhegecd")[0].text, "这个菜单");
        assert_eq!(e.input("woJS")[0].text, "我JS");

        // 2. 全小写 3 字母纯辅音缩写（ssh）不抢混简拼首位（仍可退居候选第 2~3 位）
        let ssh_cands: Vec<String> = e.input("zhegessh").into_iter().map(|c| c.text).collect();
        assert_eq!(ssh_cands[0], "这个说实话", "{ssh_cands:?}");

        // 3. 全小写 3 字母末尾不触发英文前缀补全（woxiangchr 保留「我想吃肉」）；含大写 woxiangChr 可在前两位补 Chrome
        let chr_lower: Vec<String> = e.input("woxiangchr").into_iter().map(|c| c.text).collect();
        assert_eq!(chr_lower[0], "我想吃肉", "{chr_lower:?}");
        assert!(!chr_lower.iter().any(|t| t == "我想Chrome"), "{chr_lower:?}");
        let chr_upper: Vec<String> = e.input("woxiangChr").into_iter().map(|c| c.text).collect();
        assert!(chr_upper[..2].iter().any(|t| t == "我想Chrome"), "{chr_upper:?}");

        // 4. 英文自动学习分层门槛 + 30 天衰减：
        // - 全小写合法拼音/短串（min）点 1 次不收，隔 2 天点第 2 次收下，超 90 天未用自动衰减失效
        let t0 = 1_700_000_000_000u64;
        let two_days_later = t0 + 2 * 24 * 3600 * 1000;
        e.record_english_selection_at("min", t0);
        assert_eq!(e.learned_english_at("min", t0), None);
        e.record_english_selection_at("min", two_days_later);
        assert_eq!(
            e.learned_english_at("min", two_days_later + 1_000).as_deref(),
            Some("min")
        );
        let ninety_days_later = two_days_later + 90 * 24 * 3600 * 1000;
        assert_eq!(e.learned_english_at("min", ninety_days_later), None);
        // - 显式含大写或 >=4 字母非拼音词（MyTool）点 1 次即收，且超 60 天同样衰减
        e.record_english_selection_at("MyTool", t0);
        assert_eq!(e.learned_english_at("mytool", t0 + 1_000).as_deref(), Some("MyTool"));
        assert_eq!(e.learned_english_at("mytool", ninety_days_later), None);

        // 5. 退格降权在单声母置顶之后生效：刚上屏单声母默认字「的」后退格，重打 d 不应被 pin_single_initial 强行顶回第 1 位
        e.record_backspace_rejection_at("d", "的", t0);
        let after_bs: Vec<String> = e.input_at("d", t0 + 5_000).into_iter().map(|c| c.text).collect();
        assert_ne!(after_bs.first().map(String::as_str), Some("的"), "{after_bs:?}");
    }

    #[test]
    fn settle_corrections_preserves_consumed_descending_order() {
        let mut e = engine(concat!(
            "ni hao\t你好\t900000\n",
            "ni\t你\t900000\n",
            "ni\t泥\t100000\n",
            "hao\t好\t900000\n",
            "bi hao\t必好\t500000\n",
            "mi hao\t密好\t500000\n",
            "ji hao\t记好\t500000\n",
            "li hao\t力好\t500000\n",
            "ti hao\t提好\t500000\n",
        ));
        e.set_max_candidates(30);
        let cands = e.input("nihao");
        let normal_consumed: Vec<usize> = cands
            .iter()
            .filter(|c| !is_raw_candidate(c) && c.features.typo_count == 0.0)
            .map(|c| c.consumed)
            .collect();
        assert!(
            normal_consumed.windows(2).all(|w| w[0] >= w[1]),
            "正常非原串候选须严格按 consumed 降序: {:?}",
            cands.iter().map(|c| (&c.text, c.consumed, c.features.typo_count)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn english_completions_and_mixed_guardrails_no_panic_or_false_splits() {
        let mut e = engine(concat!(
            "zhe ci\t这次\t500000\n",
            "zhe\t这\t500000\n",
            "ci\t次\t500000\n",
            "gui ding\t规定\t500000\n",
            "gui\t贵\t500000\n",
            "ding\t定\t500000\n",
            "hen\t很\t500000\n",
            "ai qing\t爱情\t500000\n",
            "ai\t爱\t500000\n",
            "qing\t情\t500000\n",
            "ke ai\t可爱\t500000\n",
            "ke\t可\t500000\n",
            "ren\t人\t500000\n",
            "ren\t任\t300000\n",
            "ren\t认\t200000\n",
            "lin\t林\t500000\n",
            "shou ji\t手机\t500000\n",
            "mo xing\t模型\t500000\n",
            "zhe\t这\t500000\n",
            "shi\t是\t500000\n",
        ));
        // 故意用小写 python 放进 english.txt，验证科技词表大小写统一优先（Python）
        e.load_english_str(
            "python\tpython\nrent\trent\nrender\trender\nlink\tlink\nvendor\tvendor\ndocker\tdocker\n",
        );

        // 1. 大小写一致性：python -> Python、golang -> Golang
        assert_eq!(e.input("python")[0].text, "Python");
        assert_eq!(e.input("golang")[0].text, "Golang");
        let gola: Vec<String> = e.input("gola").into_iter().map(|c| c.text).collect();
        assert!(gola.iter().any(|t| t == "Golang"), "gola={gola:?}");

        // 2. 纯拼音词 ren / lin 不被塞入 rent / render / link
        let ren: Vec<String> = e.input("ren").into_iter().map(|c| c.text).collect();
        assert!(!ren.iter().any(|t| t == "rent" || t == "render"), "ren={ren:?}");
        let lin: Vec<String> = e.input("lin").into_iter().map(|c| c.text).collect();
        assert!(!lin.iter().any(|t| t == "link"), "lin={lin:?}");

        // 3. 常见中文词不被弱锚点误拆（这次 / 规定 / 很贵 / 爱情 / 可爱）
        for (py, bad) in [
            ("zheci", "这CI"),
            ("guiding", "GUI定"),
            ("hengui", "很GUI"),
            ("aiqing", "AI情"),
            ("keai", "可AI"),
        ] {
            let texts: Vec<String> = e.input(py).into_iter().map(|c| c.text).collect();
            assert!(!texts.iter().any(|t| t == bad), "{py} 不应误拆成 {bad}: {texts:?}");
        }

        // 4. max_candidates 极小边界不越界 panic
        e.set_max_candidates(1);
        assert!(!e.input("gith").is_empty());
        assert!(!e.input("pyth").is_empty());
        assert!(!e.input("iphoneshouji").is_empty());
        assert!(!e.input("aimoxing").is_empty());
        e.set_max_candidates(3);
        assert!(!e.input("gith").is_empty());
        assert!(!e.input("aimoxing").is_empty());

        // 5. 双拼模式下合法双拼码（ve=zhe / ui=shi）不注入英文补全
        e.set_max_candidates(10);
        e.set_shuangpin(true);
        let ve: Vec<String> = e.input("ve").into_iter().map(|c| c.text).collect();
        assert!(!ve.iter().any(|t| t == "vendor"), "双拼 ve 不应注入英文补全: {ve:?}");
    }

    #[test]
    fn smart_typo_upgrades_spatial_t9_and_backspace_demotion() {
        let mut e = engine(concat!(
            "ru guo\t如果\t800000\n",
            "ru\t如\t10000\n",
            "gou\t够\t10000\n",
            "mei you\t没有\t900000\n",
            "mie\t灭\t5000\n",
            "you\t有\t50000\n",
            "suo yi\t所以\t850000\n",
            "sou\t搜\t8000\n",
            "yi\t一\t50000\n",
            "xue\t学\t600000\n",
            "jue de\t觉得\t700000\n",
            "ni hao\t你好\t900000\n",
            "de hao\t得好\t800000\n",
            "ce\t测\t20000\n",
            "hao\t好\t500000\n",
            "shi\t是\t900000\n",
            "shi\t事\t600000\n",
            "wo\t我\t900000\n",
            "jin tian\t今天\t800000\n",
            "wan shang\t晚上\t800000\n",
            "qu\t去\t800000\n",
            "chi fan\t吃饭\t800000\n",
        ));
        e.set_max_candidates(20);

        // 1. 高频中文习惯拼法 j/q/x/y + v 代 u：xve -> 学、jvede -> 觉得
        assert_eq!(e.input("xve")[0].text, "学");
        assert_eq!(e.input("jvede")[0].text, "觉得");

        // 2. 打破假合法拼音锁死（纯对调高频整词 vs 散字硬拼）
        assert_eq!(e.input("rugou")[0].text, "如果");
        assert_eq!(e.input("mieyou")[0].text, "没有");
        assert_eq!(e.input("souyi")[0].text, "所以");
        // 普通斜邻错键（ce -> de）在无触屏空间概率时仍保持原读音优先
        assert_eq!(e.input("cehao")[0].text, "测好");

        // 3. 手机触屏近边界空间概率键：cehao 首字母 c 落在 c/d 交界（d 代价 1.2），允许「得好」胜出
        e.set_spatial_keys(vec![vec![(b'd', 1200)], vec![], vec![], vec![], vec![]]);
        let sp = e.input("cehao");
        e.clear_spatial_keys();
        assert_eq!(sp[0].text, "得好", "触屏近边界空间概率应放行「得好」: {sp:?}");

        // 4. 长句（>= 12 字母）允许最多 3 处纠错：w o + jntian(漏i) + wnashang(对调) + chifna(对调)
        let long_fix = e.input("wojntianwnashangchifna");
        assert_eq!(
            long_fix.first().map(|c| c.text.as_str()),
            Some("我今天晚上吃饭"),
            "长句 3 处纠错应还原整句: {long_fix:?}"
        );

        // 5. 退格即时负反馈：刚上屏「是」即退格，90 秒内重打 shi 将「是」降权到「事」之后；过期后恢复
        let t0 = 1_000_000u64;
        assert_eq!(e.input_at("shi", t0)[0].text, "是");
        e.record_backspace_rejection_at("shi", "是", t0);
        assert_eq!(e.input_at("shi", t0 + 2_000)[0].text, "事");
        assert_eq!(e.input_at("shi", t0 + 100_000)[0].text, "是");

        // 6. T9 九宫格 1 处容错（按反 64462、连击 664426、正交邻键 64429 -> 你好）
        for bad_t9 in ["64462", "664426", "64429"] {
            let t9 = e.try_t9_input(bad_t9).unwrap();
            assert!(
                t9.iter().any(|c| c.text == "你好"),
                "T9 {bad_t9} 应容错召回「你好」: {t9:?}"
            );
        }

        // 7. 回归：近边界空间边（ws 的 s 邻键 a）不得阻断简拼回退（ws 仍能出「我是」）
        let mut jp = engine("wo shi\t我是\t900000\nwa\t哇\t500000\nshi\t是\t900000\nshi\t事\t600000\n");
        jp.set_spatial_keys(vec![vec![], vec![(b'a', 1200)]]);
        let ws: Vec<String> = jp.input("ws").into_iter().map(|c| c.text).collect();
        jp.clear_spatial_keys();
        assert!(ws.iter().any(|t| t == "我是"), "近边界空间边不应阻断简拼 ws -> 我是: {ws:?}");

        // 8. 回归：双拼模式下退格负反馈按双拼原始键（ui）命中降权
        jp.set_shuangpin(true);
        let t1 = 2_000_000u64;
        assert_eq!(jp.input_at("ui", t1)[0].text, "是");
        jp.record_backspace_rejection_at("ui", "是", t1);
        assert_eq!(jp.input_at("ui", t1 + 1_000)[0].text, "事");
    }

    #[test]
    fn traditional_candidates() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("zhong guo\t中国\t8000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.install_converter(Converter::from_tsv_str("国\t國\n").unwrap());
        assert_eq!(e.input("zhongguo")[0].text, "中国");
        e.set_traditional(true);
        assert_eq!(e.input("zhongguo")[0].text, "中國");
        // 分词不转，还是词库里的写法（学词、记搭配用）
        assert_eq!(e.input("zhongguo")[0].words[0].text, "中国");
    }

    #[test]
    fn traditional_phrase_candidates() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "tou fa\t头发\t8000\ngan jing\t干净\t8000\nruan jian\t软件\t8000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.install_converter(
            Converter::from_tsv_str(
                "发\t發\n干\t幹\n头\t頭\n净\t淨\n软\t軟\n头发\t頭髮\n干净\t乾淨\n软件\t軟體\n",
            )
            .unwrap(),
        );
        e.set_traditional(true);
        assert_eq!(e.input("toufa")[0].text, "頭髮");
        assert_eq!(e.input("ganjing")[0].text, "乾淨");
        // 词组可以换成台湾用语，字数也可以不同
        assert_eq!(e.input("ruanjian")[0].text, "軟體");
        assert_eq!(e.input("ruanjian")[0].words[0].text, "软件");
    }

    #[test]
    fn auto_learn_promotes_word() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let e = Engine::new(lexicon, lm);

        // 词库里没有「我特」，初始只能拿到原始串
        assert!(!e.input("wote").iter().any(|c| c.text == "我特"));

        // 选不够次数不学（默认门槛 2 次）
        e.record_selection_with_pinyin("我特", Some("wo te"));
        assert!(!e.input("wote").iter().any(|c| c.text == "我特"));

        // 第二次达到默认阈值即自动入库
        e.record_selection_with_pinyin("我特", Some("wo te"));
        assert_eq!(e.user_words().len(), 1);
        assert!(
            e.input("wote").iter().any(|c| c.text == "我特"),
            "自动学习后应当能打出 我特"
        );
    }

    fn shuangpinge_engine() -> Engine {
        engine(
            "shuang\t双\t10000\nshuang\t霜\t500\npin\t拼\t8000\npin\t频\t500\n\
             ge\t个\t20000\nge\t阁\t300\nshuang pin\t双拼\t3000\n",
        )
    }

    #[test]
    fn composed_word_is_learned_on_second_use() {
        // 以前分几次选出来的词用一次就收进用户词库，挑错一个字（你好事竣）也成了用户词：
        // 现在第一次只记成候选新词，30 天里第二次这样拼出来才收
        let e = shuangpinge_engine();
        assert!(!e.input("shuangpinge").iter().any(|c| c.text == "霜频阁"));
        let day = 24 * 3600 * 1000;
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        assert!(e.user_words().is_empty(), "第一次只是候选新词");
        assert!(e.is_new_word("霜频阁"));
        e.record_composed_word_at("霜频阁", "shuang pin ge", 20 * day);
        assert_eq!(e.user_words().len(), 1, "30 天里第二次就收");
        assert!(!e.is_new_word("霜频阁"));
        assert_eq!(e.input("shuangpinge")[0].text, "霜频阁");

        // 第二次直接选了整个词（学到的搭配让它排上来了）也算
        let e = shuangpinge_engine();
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        e.record_selection_with_pinyin_at("霜频阁", Some("shuang pin ge"), 2 * day);
        assert_eq!(e.user_words().len(), 1);

        // 隔了 30 天以上：重新算第一次
        let e = shuangpinge_engine();
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        e.record_composed_word_at("霜频阁", "shuang pin ge", 40 * day);
        assert!(e.user_words().is_empty());
        assert!(e.is_new_word("霜频阁"));
    }

    #[test]
    fn auto_learn_uses_decayed_heat() {
        // 很久以前零零散散选过的不算数：每隔 60 天选一次，热度一直到不了 3
        let e = engine("ni hao\t你好\t10000\n");
        let day = 24 * 3600 * 1000;
        for i in 0..5 {
            e.record_selection_with_pinyin_at("我特", Some("wo te"), i * 60 * day);
        }
        assert!(e.user_words().is_empty(), "{:?}", e.user_words());
        // 一天里选三次就够
        for i in 0..3 {
            e.record_selection_with_pinyin_at("沃特", Some("wo te"), 400 * day + i);
        }
        assert_eq!(e.user_words().len(), 1);
    }

    #[test]
    fn one_old_pick_stops_promoting() {
        // 误选一次的词以前会一直排第一（热度衰减没有下限）；热度掉到半次以下就不再提前。
        // 频次差得远，排序特征里的热度本身翻不过来，排第一靠的是「上次选过的放第一」
        let e = engine("shi jian\t时间\t9000\nshi jian\t事件\t800\n");
        e.record_selection_at("事件", 0);
        let day = 24 * 3600 * 1000;
        assert_eq!(e.input_at("shijian", day)[0].text, "事件", "刚选过的提前");
        assert_eq!(e.input_at("shijian", 29 * day)[0].text, "事件", "一个月以内还提前");
        assert_eq!(e.input_at("shijian", 45 * day)[0].text, "时间", "一个半月以后回到原位");
    }

    #[test]
    fn undo_learning_rolls_back_one_selection() {
        let e = shuangpinge_engine();
        e.add_user_word("wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        e.set_context("我特");
        let start = e.learn_mark();
        // 选够次数自动收词、学搭配、记候选新词
        for _ in 0..3 {
            e.record_selection_with_pinyin("双拼", Some("shuang pin"));
        }
        e.record_composed_word("霜频阁", "shuang pin ge");
        let end = e.learn_mark();
        assert!(e.user_words().iter().any(|(_, w, _)| w == "双拼"));
        assert!(e.pair_count() >= 1);
        assert!(e.is_new_word("霜频阁"));
        assert!(e.undo_learning(start, end));
        assert_eq!(e.history_count("双拼"), 0);
        assert_eq!(e.history_count("霜频阁"), 0);
        assert!(!e.is_new_word("霜频阁"));
        assert_eq!(e.pair_count(), 0, "我特 -> 双拼 退掉");
        let words: Vec<String> = e.user_words().into_iter().map(|(_, w, _)| w).collect();
        assert_eq!(words, ["我特"], "自动收的退掉，原来的用户词不动");
        assert_eq!(e.history_count("我特"), 1, "之前的学习不动");
        assert!(!e.undo_learning(start, end), "撤销过的不再撤销");

        // 撤销以后又被别处学过的不动
        let start = e.learn_mark();
        e.record_selection("双拼");
        let end = e.learn_mark();
        e.record_selection("双拼");
        e.undo_learning(start, end);
        assert_eq!(e.history_count("双拼"), 2, "后来又选的一次在，撤销不去碰");
    }

    #[test]
    fn long_composed_sentence_still_needs_repeats() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let e = Engine::new(lexicon, lm);
        // 先选句首词再选剩下的长句：不当造词，一次不进词库
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        assert!(e.user_words().is_empty());
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        assert_eq!(e.user_words().len(), 1);
    }

    #[test]
    fn composed_word_respects_auto_learn_off() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let config = EngineConfig {
            auto_learn: false,
            ..EngineConfig::default()
        };
        let e = Engine::new(lexicon, lm).with_config(config);
        e.record_composed_word("我特", "wo te");
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn auto_learn_can_be_disabled() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let config = EngineConfig {
            auto_learn: false,
            ..EngineConfig::default()
        };
        let e = Engine::new(lexicon, lm).with_config(config);
        for _ in 0..5 {
            e.record_selection_with_pinyin("我特", Some("wo te"));
        }
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn single_char_auto_learn_stays_in_history_not_user_dict() {
        let lex = MemoryLexicon::from_tsv_str(
            "kun\t困\t20000000\nkun\t堃\t200\nming\t明\t20000000\n",
        )
        .unwrap();
        let e = Engine::new(Arc::new(lex), Arc::new(BigramLm::default()));
        for _ in 0..4 {
            e.record_selection_with_pinyin("堃", Some("kun"));
        }
        // 单字只记选字历史，不写入用户词库，避免以高词频干扰整句束搜索拼接
        assert!(
            e.user_words().is_empty(),
            "单字不应自动写入用户词库: {:?}",
            e.user_words()
        );
        // 单打 kun 时靠选字历史仍提至第 2 位（对齐微信 SingleUserWordCanbeSecond）
        let single = e.input("kun");
        assert_eq!(single[0].text, "困");
        assert_eq!(single[1].text, "堃");
        // 多字拼接 kunming 不被冷僻单字「堃」劫持
        let multi = e.input("kunming");
        assert_eq!(multi[0].text, "困明");
    }

    #[test]
    fn context_disambiguates_homophones() {
        // 同一拼音，两个候选：先（高频）、西安（低频）
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t50000\nxi an\t西安\t1000\n").unwrap());
        // TSV 加载器会把二元组计数也记进一元，所以这里额外给「先」补一条
        // 高频搭配，让它在**没有上下文**时仍然靠词频胜出。
        let lm: Arc<dyn LanguageModel> = Arc::new(
            BigramLm::from_bigram_tsv_str("我\t西安\t9990\n我\t先\t10\n先\t的\t100000\n").unwrap(),
        );
        let e = Engine::new(lexicon, lm);

        // 没有上下文时，词频决定：先
        assert_eq!(e.input("xian")[0].text, "先");

        // 有上下文「我」之后，语言模型应当把 西安 顶上来
        e.set_context("我");
        assert_eq!(e.input("xian")[0].text, "西安", "上下文应当消除同音词歧义");
    }

    #[test]
    fn arpa_context_disambiguates() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t50000\nxi an\t西安\t1000\n").unwrap());
        let arpa = "\\data\\\nngram 1=3\nngram 2=2\n\n\\1-grams:\n-1.0\t我\n-1.0\t先\n-1.0\t西安\n\n\\2-grams:\n-0.01\t我 西安\n-4.0\t我 先\n\n\\end\\\n";
        let lm: Arc<dyn LanguageModel> =
            Arc::new(ArpaLm::from_arpa_str(arpa).expect("ARPA 解析失败"));
        let e = Engine::new(lexicon, lm);
        assert_eq!(e.input("xian")[0].text, "先");
        e.set_context("我");
        assert_eq!(e.input("xian")[0].text, "西安");
    }

    #[test]
    fn context_uses_last_character() {
        // 中文上下文通常没有空格，必须能退到「最后一个字」去查 bigram
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("shi\t是\t50000\nshi\t事\t30000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(
            BigramLm::from_bigram_tsv_str(
                "做\t事\t9990\n做\t是\t10\n是\t的\t100000\n事\t的\t100000\n",
            )
            .unwrap(),
        );
        let e = Engine::new(lexicon, lm);
        assert_eq!(e.input("shi")[0].text, "是");

        e.set_context("我今天做");
        assert_eq!(
            e.input("shi")[0].text,
            "事",
            "多字上下文应当用最后一个字查二元组"
        );
    }

    #[test]
    fn completion_does_not_extend_unknown_head() {
        // shesh：只能是 she + sh*，不能把 shesh 整体当成能解析的头
        let e = engine("she shi\t设施\t500\nshe\t设\t100\n");
        assert!(e.input("shesh").iter().any(|c| c.text == "设施"));
    }

    #[test]
    fn completion_extends_the_last_syllable() {
        // 「shesh」尾巴是 sh，应当能补成 设施(she shi)
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "she shi\t设施\t9000\nshe sha\t射杀\t500\nshe shou\t射手\t400\n",
            )
            .unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        let list = e.input("shesh");
        assert!(
            list.iter().take(3).any(|c| c.text == "设施"),
            "应当补出 设施: {:?}",
            list.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn input_xian() {
        let e = default_engine();
        let cands = e.input("xian");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"先"), "{:?}", texts);
        assert!(texts.contains(&"西安"), "{:?}", texts);
    }

    #[test]
    fn apostrophe_does_not_yield_xian_word() {
        let e = default_engine();
        let cands = e.input("xi'an");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"西安"), "{:?}", texts);
        // 强制切分后不应再出现消费整串 xi'an 的单音节 xian 对应的 先。
        assert!(
            !cands.iter().any(|c| c.text == "先" && c.consumed == "xi'an".len()),
            "{:?}",
            cands
        );
    }

    #[test]
    fn jianpin_fallback() {
        let e = default_engine();
        let cands = e.input("zg");
        assert!(cands.iter().any(|c| c.text == "中国"), "{:?}", cands);
    }

    #[test]
    fn single_initial_pins_the_common_char_first() {
        // #156：只打 l，词频更高的「来」「里」不能排在「了」前面；选过别的字也不换掉第一个
        let e = engine(concat!(
            "lai\t来\t14837007\n",
            "li\t里\t7329328\n",
            "le\t了\t3481243\n",
            "liao\t了\t999\n",
            "ba\t把\t3798288\n",
            "bu\t不\t2985809\n",
            "fa\t发\t3000000\n",
            "fang\t放\t4000000\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(texts("l")[0], "了", "{:?}", texts("l"));
        assert_eq!(texts("b")[0], "不", "{:?}", texts("b"));
        // 没列的声母照词频
        assert_eq!(texts("f")[0], "放", "{:?}", texts("f"));
        // 打全的拼音不受影响
        assert_eq!(texts("lai")[0], "来");
        for _ in 0..5 {
            e.record_selection("来");
        }
        let l = texts("l");
        assert_eq!(&l[..2], ["了", "来"], "选过的字排第二，第一个不变：{l:?}");
    }

    #[test]
    fn strongly_picked_char_becomes_first_and_goes_back() {
        // #156：这几天一直在打「赖」（礼单），l 的首选跟着变成「赖」；不再选它、又选回「了」以后回去
        let e = engine(concat!(
            "lai\t来\t14837007\n",
            "le\t了\t3481243\n",
            "lai\t赖\t200000\n",
            "ma\t吗\t100000\n",
            "ma\t骂\t1\n",
        ));
        let texts = |raw: &str, at: u64| e.input_at(raw, at).into_iter().map(|c| c.text).collect::<Vec<_>>();
        for t in 0..8 {
            e.record_selection_at("赖", t);
        }
        assert_eq!(texts("l", 100)[0], "赖", "{:?}", texts("l", 100));
        assert_eq!(texts("lai", 100)[0], "赖", "打全的拼音也一样");
        // 又常选「了」：「赖」不再是它的两倍以上，首选回到「了」
        for t in 200..205 {
            e.record_selection_at("了", t);
        }
        assert_eq!(texts("l", 300)[0], "了", "{:?}", texts("l", 300));
        // 选几次的生僻字还是排第二（#161）
        for t in 0..4 {
            e.record_selection_at("骂", t);
        }
        assert_eq!(&texts("ma", 100)[..2], ["吗", "骂"]);
    }

    #[test]
    fn single_char_backspace_reselect_and_legacy_c_line_do_not_hijack_de() {
        let e = engine(concat!(
            "de\t的\t486361189\n",
            "de\t得\t1000840\n",
            "de\t地\t412373\n",
            "shi jie\t世界\t500000\n",
            "shi jie\t视界\t10000\n",
        ));
        let now = 1_000_000_u64;
        for i in 0..5 {
            e.record_selection_for_input_at(Some("de"), "的", Some("de"), now + i * 1000);
        }
        // 1. 单字退格改选一次「的 -> 得」不应把「的」的高热度灌给「得」，也不应写入永久 c 行
        e.record_backspace_rejection_at("de", "的", now + 10_000);
        e.record_selection_for_input_at(Some("de"), "得", Some("de"), now + 11_000);
        // 过了 90 秒短时退格窗口后，「de」仍应以「的」为首位
        let after_ttl: Vec<String> = e
            .input_at("de", now + 120_000)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(after_ttl[0], "的", "单字退格不应永久劫持首位：{after_ttl:?}");

        // 2. 即使加载了旧版遗留的「c\t的\t得」和旧版 user.tsv 单字「de\t得」，首位仍保持「的」
        let dir = std::env::temp_dir().join(format!("wowtype-de-hijack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hist_path = dir.join("history.tsv");
        let user_path = dir.join("user.tsv");
        std::fs::write(&hist_path, format!("c\t的\t得\t5\t{}\n", now + 120_000)).unwrap();
        std::fs::write(&user_path, "de\t得\t500000000\n").unwrap();
        e.load_history(&hist_path).unwrap();
        e.load_user_dict(&user_path).unwrap();
        let after_legacy: Vec<String> = e
            .input_at("de", now + 130_000)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(after_legacy[0], "的", "旧版单字 c 行和 user.tsv 不应劫持首位：{after_legacy:?}");
        std::fs::remove_dir_all(&dir).ok();

        // 3. 多字词退格改选仍生效，但用户后续主动跳过新首位选回原词时立刻撤销纠偏
        let _ = e.input_at("shijie", now + 200_000);
        e.record_backspace_rejection_at("shijie", "世界", now + 201_000);
        e.record_selection_for_input_at(Some("shijie"), "视界", Some("shi jie"), now + 202_000);
        let after_corr: Vec<String> = e
            .input_at("shijie", now + 350_000)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(after_corr[0], "视界", "多字词退格改选生效：{after_corr:?}");
        // 用户跳过首位「视界」主动选回「世界」
        e.record_selection_for_input_at(Some("shijie"), "世界", Some("shi jie"), now + 351_000);
        let after_revert: Vec<String> = e
            .input_at("shijie", now + 352_000)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(after_revert[0], "世界", "主动选回原词后撤销旧纠偏：{after_revert:?}");
    }

    #[test]
    fn polyphonic_char_heat_stays_with_its_reading() {
        // #318：用 he 天天选「和」，打 huo 时「和」不该被当成最近常选的字顶到「或」前面
        let lexicon = concat!(
            "he\t和\t9000000\n",
            "huo\t活\t3000000\n",
            "huo\t或\t1000000\n",
            "huo\t和\t50000\n",
        );
        let e = engine(lexicon);
        let texts = |e: &Engine, raw: &str, at: u64| e.input_at(raw, at).into_iter().map(|c| c.text).collect::<Vec<_>>();
        for t in 0..20 {
            e.record_selection_with_pinyin_at("和", Some("he"), t);
        }
        assert_eq!(texts(&e, "he", 100)[0], "和");
        assert_ne!(texts(&e, "huo", 100)[0], "和", "{:?}", texts(&e, "huo", 100));
        // 在 huo 下常选「或」，首选就是「或」
        for t in 100..108 {
            e.record_selection_with_pinyin_at("或", Some("huo"), t);
        }
        assert_eq!(texts(&e, "huo", 200)[0], "或", "{:?}", texts(&e, "huo", 200));
        // 只打声母照旧按字：常选的「和」还是排第一（#156 那条不变）
        assert_eq!(texts(&e, "h", 200)[0], "和");

        // 升级前只按字记的热度：这个字第一次按读音记时，都算在这次的读音上
        let e = engine(lexicon);
        for t in 0..8 {
            e.record_selection_at("或", t);
            e.record_selection_at("和", t);
        }
        e.record_selection_with_pinyin_at("或", Some("huo"), 10);
        e.record_selection_with_pinyin_at("和", Some("he"), 10);
        assert_eq!(texts(&e, "huo", 20)[0], "或", "{:?}", texts(&e, "huo", 20));
        assert!(e.history_heat("或|huo", 20) > 8.0);
        assert_eq!(e.history_heat("和|huo", 20), 0.0);
        // 撤销学习连按读音记的一起退回去
        let mark = e.learn_mark();
        e.record_selection_with_pinyin_at("和", Some("huo"), 30);
        assert!(e.history_heat("和|huo", 30) > 0.0);
        assert!(e.undo_learning(mark, e.learn_mark()));
        assert_eq!(e.history_heat("和|huo", 30), 0.0);
        // 忘掉这个字：按读音记的也去掉
        assert!(e.forget_word("和"));
        assert_eq!(e.history_heat("和|he", 30), 0.0);
        assert_eq!(e.history_heat("和|", 30), 0.0);
        assert!(e.history_heat("或|huo", 30) > 0.0);
    }

    #[test]
    fn single_letters_and_dead_syllables_still_give_candidates() {
        // 以前这几种输入一个候选都没有：
        // - 单独的 r 被当成儿化标记，整个输入报错
        // - hm 能切成叹词音节，可词库里没有 hm 的词，也不去试简拼
        // - qv、xv、yv 是扩展音节，词库却记在 qu、xu、yu 下面
        let e = engine(concat!(
            "ren\t人\t50000\n",
            "ri\t日\t30000\n",
            "hou mian\t后面\t20000\n",
            "hao ma\t好吗\t10000\n",
            "qu\t去\t80000\n",
            "xu yao\t需要\t40000\n",
            "yu\t与\t30000\n",
            "ju zi\t句子\t9000\n",
            "quan bu\t全部\t9000\n",
            "hua\t花\t9000\n",
            "lv\t绿\t9000\n",
            "lu\t路\t9000\n",
        ));
        let has = |raw: &str, want: &str| {
            let c = e.input(raw);
            assert!(c.iter().any(|c| c.text == want), "{raw} 应有 {want}：{:?}", c.iter().map(|c| &c.text).collect::<Vec<_>>());
        };
        has("r", "人");
        has("r", "日");
        has("hm", "后面");
        has("hm", "好吗");
        has("qv", "去");
        has("xvyao", "需要");
        has("yv", "与");
        has("jvzi", "句子");
        has("qvanbu", "全部");
        // 儿化照旧
        has("hua'r", "花");
        // lv 还是绿，不变成路
        assert_eq!(e.input("lv").first().map(|c| c.text.as_str()), Some("绿"));
    }

    #[test]
    fn mixed_full_and_initial_only_syllables() {
        // 有的音节只打声母（省略韵母）：k yi -> 可以，yong z wen -> 用中文
        let e = engine(concat!(
            "ke yi\t可以\t50000\n",
            "ke\t可\t20000\n",
            "kui\t亏\t3000\n",
            "yi\t一\t100000\n",
            "yong\t用\t30000\n",
            "zhong wen\t中文\t20000\n",
            "zheng wen\t正文\t2000\n",
            "zen\t怎\t5000\n",
            "wen\t文\t10000\n",
        ));
        assert_eq!(e.input("kyi")[0].text, "可以");
        assert_eq!(e.input("yongzwen")[0].text, "用中文");
        // 打全了照旧
        assert_eq!(e.input("keyi")[0].text, "可以");
        assert_eq!(e.input("yongzhongwen")[0].text, "用中文");
    }

    #[test]
    fn stretched_mixed_parse_does_not_bury_raw_input() {
        // 没有英文词表时，Hello 被混简拼凑成「合理了哦」，原样输入不能垫底
        let e = engine(concat!(
            "he li\t合理\t50000\n",
            "le o\t了哦\t30000\n",
            "ke yi\t可以\t50000\n",
        ));
        assert_eq!(e.input("Hello")[0].text, "Hello");
        // 省略在词里面的照旧
        assert_eq!(e.input("kyi")[0].text, "可以");
    }

    #[test]
    fn erhua() {
        let e = default_engine();
        let cands = e.input("huar");
        assert!(cands.iter().any(|c| c.text == "花儿"), "{:?}", cands);
    }

    #[test]
    fn empty_input() {
        let e = default_engine();
        assert!(e.input("").is_empty());
        assert!(e.input("   ").is_empty());
    }

    #[test]
    fn unknown_input_falls_back_to_pinyin() {
        let e = engine("");
        let cands = e.input("xian");
        assert!(!cands.is_empty());
        assert_eq!(cands[0].text, "xian");
    }

    fn beam_path(words: &[(&str, &str, usize, usize, bool)]) -> BeamPath {
        // (字, 拼音, 只打了声母的音节数, 纠错数, 词库认识)
        let words: Vec<BeamWord> = words
            .iter()
            .map(|&(text, pinyin, abbrev, typos, known)| BeamWord {
                text: text.into(),
                pinyin: pinyin.into(),
                freq: 1.0,
                known,
                syllable_count: pinyin.split_whitespace().count(),
                jianpin: abbrev > 0,
                abbrev,
                ends_abbrev: false,
                typos,
                swaps: 0,
                typo_cost: 0.0,
                completion: 0,
                start: 0,
                end: 0,
            })
            .collect();
        BeamPath {
            text: words.iter().map(|w| w.text.as_str()).collect(),
            pinyin: words.iter().map(|w| w.pinyin.as_str()).collect::<Vec<_>>().join(" "),
            words,
            score: 0.0,
            lm_score: 0.0,
            lexical_cost: 0.0,
            coverage: 1.0,
            jianpin: false,
            typos: 0,
            completion: 0,
        }
    }

    #[test]
    fn nnlm_skips_garbage_paths() {
        // sdsjdsds：每个字母都只是声母，凑出来的整句不值得让模型重排（#227）
        let garbage = beam_path(&[
            ("说的", "s d", 2, 0, true),
            ("是", "s", 1, 0, true),
            ("假的", "j d", 2, 0, true),
            ("山东省", "s d s", 3, 0, true),
        ]);
        assert_eq!(weak_syllables(&garbage), 8);
        // 打全的长句，最后一个音节只打了声母、中间纠了一处错：照样重排
        let sentence = beam_path(&[
            ("我想", "wo xiang", 0, 0, true),
            ("去", "qu", 0, 0, true),
            ("字节", "zi jie", 0, 1, true),
            ("上班", "shang b", 1, 0, true),
        ]);
        assert_eq!(weak_syllables(&sentence), 3);
        assert!(weak_syllables(&sentence) * 2 <= 7);
        // 词库不认识的段整段算
        let raw = beam_path(&[("qwer", "q w e r", 0, 0, false), ("你", "ni", 0, 0, true)]);
        assert_eq!(weak_syllables(&raw), 4);
    }

    #[test]
    fn typed_reading_is_what_the_letters_say() {
        // 每个音节都打全了、词库里都有：照着读的，没纠错
        let typed = beam_path(&[("测", "ce", 0, 0, true), ("好", "hao", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&typed), Some(0));
        // c 当成按错的 d：也是「照着读」的形状，但纠了一处
        let mut corrected = beam_path(&[("的", "de", 0, 1, true), ("好", "hao", 0, 0, true)]);
        corrected.typos = 1;
        assert_eq!(typed_reading_typos(&corrected), Some(1));
        // 中间夹着只打了声母的音节（zh r ge）、词库不认识的段：不算
        let abbrev = beam_path(&[("主人", "zh r", 2, 0, true), ("个", "ge", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&abbrev), None);
        let raw = beam_path(&[("qw", "q w", 0, 0, false), ("你", "ni", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&raw), None);
        // 最后一个音节还没打完（ce hao h）：算
        let mut tail = beam_path(&[("测", "ce", 0, 0, true), ("好好", "hao h", 1, 0, true)]);
        tail.words[1].ends_abbrev = true;
        assert_eq!(typed_reading_typos(&tail), Some(0));
    }

    #[test]
    fn corrected_candidates_never_outrank_the_typed_reading() {
        let cand = |text: &str, pinyin: &str, score: f64, typos: f32| Candidate {
            text: text.into(),
            pinyin: pinyin.into(),
            score,
            features: Feature {
                typo_count: typos,
                typo: if typos > 0.0 { 1.0 } else { 0.0 },
                ..Feature::default()
            },
            words: Vec::new(),
            consumed: 0,
        };
        // cehao：纠错出来的「的好」分数高得多（词频、神经语言模型），也只能排在「测好」后面
        let mut list = vec![
            cand("的好", "de hao", -18.0, 1.0),
            cand("测好", "ce hao", -30.0, 0.0),
            cand("得好", "de hao", -32.0, 1.0),
        ];
        typed_reading_first(&mut list, &[Some(1), Some(0), Some(1)]);
        assert!(list[0].score < list[1].score, "{:?}", list[0].score);
        assert_eq!(list[1].score, -30.0);
        assert_eq!(list[2].score, -32.0, "本来就在后面的不动");

        // jintiam：照字母读要四个音节（jin ti a m），纠一处的「今天」两个音节就读完了，不压
        let mut list = vec![
            cand("今天", "jin tian", -17.0, 1.0),
            cand("金提阿玛", "jin ti a m", -50.0, 0.0),
        ];
        typed_reading_first(&mut list, &[Some(1), Some(0)]);
        assert_eq!(list[0].score, -17.0);

        // cehaohoi：纠一处就读得通（测好后），纠两处的（的好后）不能排到它前面
        let mut list = vec![
            cand("的好后", "de hao hou", -20.0, 2.0),
            cand("测好后", "ce hao hou", -35.0, 1.0),
        ];
        typed_reading_first(&mut list, &[Some(2), Some(1)]);
        assert!(list[0].score < list[1].score);

        // 没有照着读的读法（shijain、zhrge）：纠错的照常排第一
        let mut list = vec![cand("时间", "shi jian", -10.0, 1.0)];
        typed_reading_first(&mut list, &[None]);
        assert_eq!(list[0].score, -10.0);
    }

    #[test]
    fn typed_syllables_win_over_a_frequent_neighbour_key() {
        // d 就在 c 上面：「的」「得好」的词频比「测」高几个数量级，打的是 ce 就该出 ce 的字
        let e = engine(concat!(
            "de\t的\t90000000\n",
            "de\t得\t9000000\n",
            "de hao\t得好\t800000\n",
            "ce\t测\t20000\n",
            "ce\t侧\t15000\n",
            "hao\t好\t5000000\n",
            "hou\t后\t4000000\n",
        ));
        e.set_context("我本地");
        for (input, want) in [("cehao", "测好"), ("cehaohou", "测好后")] {
            let texts: Vec<String> = e.input(input).into_iter().map(|c| c.text).collect();
            assert_eq!(texts[0], want, "{input}: {texts:?}");
            // 按的那个音节的单字都要选得到
            for single in ["测", "侧"] {
                assert!(texts.iter().any(|t| t == single), "{input} 没有「{single}」：{texts:?}");
            }
        }
    }

    fn ranked(text: &str, pinyin: &str, typos: f32, consumed: usize) -> Candidate {
        Candidate {
            text: text.into(),
            pinyin: pinyin.into(),
            score: 0.0,
            features: Feature {
                typo_count: typos,
                typo: if typos > 0.0 { 1.0 } else { 0.0 },
                coverage_score: 1.0,
                ..Feature::default()
            },
            words: vec![CandidateWord {
                text: text.into(),
                pinyin: pinyin.into(),
                freq: 1000.0,
                known: true,
            }],
            consumed,
        }
    }

    #[test]
    fn corrections_have_a_quota_when_the_input_reads_as_typed() {
        // nishi：照着打读得通，第一名是「你是」。纠错出来的整词以前成片接在句首单字后面，
        // ni 剩下的单字被压到好几页以后。只留最前面的 TYPO_QUOTA 个，其余挪到最后
        let mut list = vec![
            ranked("你是", "ni shi", 0.0, 5),
            ranked("你", "ni", 0.0, 2),
            ranked("即使", "ji shi", 1.0, 5),
            ranked("笔试", "bi shi", 1.0, 5),
            ranked("及时", "ji shi", 1.0, 5),
            ranked("迷失", "mi shi", 1.0, 5),
            ranked("技师", "ji shi", 1.0, 5),
            ranked("倪", "ni", 0.0, 2),
            ranked("霓", "ni", 0.0, 2),
        ];
        settle_corrections(&mut list, 5);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            ["你是", "你", "即使", "笔试", "及时", "倪", "霓", "迷失", "技师"],
            "只留 {TYPO_QUOTA} 个纠错候选在原位，其余到最后，先后不变"
        );
        assert!(
            list.windows(2).all(|w| w[0].score > w[1].score),
            "分数跟着顺序递减"
        );

        // 名额以内的不动
        let mut list = vec![
            ranked("今天", "jin tian", 0.0, 7),
            ranked("见天", "jian tian", 1.0, 7),
            ranked("今", "jin", 0.0, 3),
        ];
        settle_corrections(&mut list, 7);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["今天", "见天", "今"]);

        // 简拼排第一也算读得通（mhw 的「美猴王」）：纠错的照样有名额
        let mut list = vec![ranked("美猴王", "m h w", 0.0, 3)];
        list[0].features.full_jianpin = 1.0;
        for word in ["木屋", "木纹", "目无", "牧文", "木碗"] {
            list.push(ranked(word, "mu wu", 1.0, 3));
        }
        list.push(ranked("没", "m", 0.0, 1));
        settle_corrections(&mut list, 3);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["美猴王", "木屋", "木纹", "目无", "没", "牧文", "木碗"]);
    }

    #[test]
    fn corrections_are_not_capped_when_the_top_is_a_correction() {
        // jintiam：纠一处的「今天」两个音节就读完了，照着打要四个音节（金提阿玛）。这串字母多半就是按错了，
        // 纠错的是正经候选：不让位，也不限名额
        let mut list = vec![
            ranked("今天", "jin tian", 1.0, 7),
            ranked("金提阿玛", "jin ti a ma", 0.0, 7),
            ranked("今", "jin", 0.0, 3),
            ranked("今日", "jin ri", 1.0, 5),
            ranked("简体", "jian ti", 1.0, 5),
            ranked("金田", "jin tian", 1.0, 7),
            ranked("进", "jin", 0.0, 3),
        ];
        let before: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        settle_corrections(&mut list, 7);
        let after: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        assert_eq!(after, before);

        // zhognguo：没有照着打的读法，同样不动
        let mut list = vec![
            ranked("中国", "zhong guo", 1.0, 8),
            ranked("钟国", "zhong guo", 1.0, 8),
            ranked("种过", "zhong guo", 1.0, 8),
            ranked("重过", "zhong guo", 1.0, 8),
            ranked("中", "zh", 0.0, 2),
        ];
        let before: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        settle_corrections(&mut list, 8);
        let after: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        assert_eq!(after, before);
    }

    #[test]
    fn the_last_step_puts_a_correction_behind_the_typed_reading() {
        // 不管前面哪一步把纠错的挪到了第一个，最后一步都把它放回照着打的读法后面（音节不比它少时）
        let mut list = vec![
            ranked("谁还要", "shei hai yao", 1.0, 9),
            ranked("谁嗨哟", "shei hai yo", 0.0, 9),
            ranked("谁", "shei", 0.0, 4),
        ];
        settle_corrections(&mut list, 9);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["谁嗨哟", "谁还要", "谁"]);

        // 用户选过的纠错词不挪、不占名额
        let mut list = vec![
            ranked("你是", "ni shi", 0.0, 5),
            ranked("即使", "ji shi", 1.0, 5),
            ranked("笔试", "bi shi", 1.0, 5),
            ranked("及时", "ji shi", 1.0, 5),
            ranked("迷失", "mi shi", 1.0, 5),
            ranked("技师", "ji shi", 1.0, 5),
            ranked("你", "ni", 0.0, 2),
        ];
        list[4].features.history_use_count = 2.0;
        settle_corrections(&mut list, 5);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["你是", "即使", "笔试", "及时", "迷失", "你", "技师"]);
    }

    #[test]
    fn typos_never_end_up_ahead_of_the_typed_reading() {
        // sheihaiyo：前面的步骤把补全的整句挪走以后，纠错的「谁还要」又到了第一个
        let mut list = vec![
            ranked("谁还要", "shei hai yao", 1.0, 9),
            ranked("谁嗨哟", "shei hai yo", 0.0, 9),
            ranked("谁还有", "shei hai you", 0.0, 9),
        ];
        typos_after_typed(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["谁嗨哟", "谁还要", "谁还有"]);
        assert!(
            list.windows(2).all(|w| w[0].score > w[1].score),
            "分数跟着顺序递减"
        );

        // 纠错以后音节更少（jintiam -> 今天）：不挪
        let mut list = vec![
            ranked("今天", "jin tian", 1.0, 7),
            ranked("金蹄啊", "jin ti a", 0.0, 7),
        ];
        typos_after_typed(&mut list);
        assert_eq!(list[0].text, "今天");
    }

    #[test]
    fn prefix_words_follow_the_typed_syllables_when_the_top_is_a_correction() {
        // yusezhi：第一名「越职」是删掉 s 纠出来的（yue zhi），按它对齐的话 yu、yu se 一个边界都对不上，
        // 句首词（语塞、雨）全被筛掉，以前一共只剩 6 个候选
        let result = vec![
            ranked("越职", "yue zhi", 1.0, 7),
            ranked("雨色质", "yu se zhi", 0.0, 7),
        ];
        let mut prefix = vec![
            ranked("语塞", "yu se", 0.0, 4),
            ranked("雨", "yu", 0.0, 2),
            ranked("越", "yue", 1.0, 3),
        ];
        prefix_on_syllable_boundaries(&result, "yusezhi", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert!(
            texts.contains(&"语塞") && texts.contains(&"雨"),
            "{texts:?}"
        );

        // gaj：第一名「感」是单音节的纠错词，以前一个句首词都不留（ga 的单字没了）
        let result = vec![ranked("感", "gan", 1.0, 3), ranked("噶举", "ga ju", 0.0, 3)];
        let mut prefix = vec![ranked("嘎", "ga", 0.0, 2)];
        prefix_on_syllable_boundaries(&result, "gaj", &mut prefix);
        assert_eq!(prefix.len(), 1);
    }

    #[test]
    fn typed_reading_of_a_char_survives_a_cheaper_correction() {
        // 蹲：dun 常用、cun 冷门。纠错把 c 读成 d 得到的「蹲」便宜得多，以前同一个跨度里按代价去重，
        // 照着打的 cun 被去掉，纠错的又因为第一名没纠错被筛掉，cunzai 里一个「蹲」都没有
        let e = engine(concat!(
            "cun zai\t存在\t500000\n",
            "cun\t存\t90000\n",
            "cun\t村\t80000\n",
            "dun\t蹲\t66158\n",
            "cun\t蹲\t1\n",
            "zai\t在\t900000\n",
        ));
        let found = e.input("cunzai");
        assert_eq!(found[0].text, "存在");
        assert!(
            found.iter().any(|c| c.text == "蹲" && c.pinyin == "cun"),
            "{:?}",
            found.iter().map(|c| (&c.text, &c.pinyin)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn completions_go_after_every_exact_word() {
        // fangxiangji：「放像机」已经第一，补全的「方向键」（jian）也不能压在打全了的「芳香剂」前面
        let mut completion = ranked("方向键", "fang xiang jian", 0.0, 11);
        completion.features.prefix_completion = 1.0;
        let mut list = vec![
            ranked("放像机", "fang xiang ji", 0.0, 11),
            completion,
            ranked("芳香剂", "fang xiang ji", 0.0, 11),
        ];
        completions_after_exact_words(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["放像机", "芳香剂", "方向键"]);
    }

    #[test]
    fn typed_prefixes_stay_when_the_top_is_a_correction() {
        // jitnian：第一名「今天」（jin tian）纠了一处，和字母一个音节边界都对不上；
        // 照着打的 ji 的字以前全被筛掉，候选只剩「今天」「金田」
        let result = vec![ranked("今天", "jin tian", 1.0, 7)];
        let mut prefix = vec![
            ranked("几", "ji", 0.0, 2),
            ranked("进", "jin", 1.0, 3),
        ];
        prefix_on_syllable_boundaries(&result, "jitnian", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["几"]);
    }

    #[test]
    fn a_corrected_word_does_not_drop_typed_sentences_as_junk() {
        // meiyuo：第一名「没有」是 yuo 当成 you 纠出来的；拿它当「打全了的整词」去筛硬凑的整句，
        // 照着打的「没雨哦」就整个没了
        let mut corrected = ranked("没有", "mei you", 1.0, 6);
        corrected.score = -8.0;
        let mut typed = ranked("没雨哦", "mei yu o", 0.0, 6);
        typed.words = [("没", "mei"), ("雨", "yu"), ("哦", "o")]
            .iter()
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.to_string(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        typed.score = -20.0;
        let mut result = vec![corrected, typed];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(result.iter().any(|c| c.text == "没雨哦"));
    }

    #[test]
    fn a_long_tail_completion_is_not_mistaken_for_jianpin() {
        // daziy：第一名「打字员」的末音节是补全出来的（y -> yuan），比字母多三个。以前只看长度就当成简拼、
        // 句首词整个不筛：纠错出来的「带」（dai）留着，排到 da 的常用字前面
        let mut top = ranked("打字员", "da zi yuan", 0.0, 5);
        top.features.prefix_completion = 3.0;
        let result = vec![top];
        let mut prefix = vec![
            ranked("打字", "da zi", 0.0, 4),
            ranked("带", "dai", 1.0, 3),
            ranked("大", "da", 0.0, 2),
            ranked("打", "da", 0.0, 2),
        ];
        prefix_on_syllable_boundaries(&result, "daziy", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["打字", "打", "大"], "纠错的句首字去掉，照着打的按音节边界留");

        // 真的简拼（zgrm -> 中国人民）照旧不按边界筛
        let mut top = ranked("中国人民", "zhong guo ren min", 0.0, 4);
        top.features.full_jianpin = 1.0;
        let result = vec![top];
        let mut prefix = vec![ranked("中国", "zhong guo", 0.0, 2)];
        prefix_on_syllable_boundaries(&result, "zgrm", &mut prefix);
        assert_eq!(prefix.len(), 1);
    }

    #[test]
    fn a_typed_prefix_word_wins_over_the_same_word_from_a_correction() {
        // lingjias：句首词「凌驾」（ling jia，s 留着接着打）和把 s 当成多按的键纠出来的整词「凌驾」字一样。
        // 留照着打的句首词：以前它被纠错的整词去重掉，选「凌驾」会把刚打的 s 吞掉
        let mut top = ranked("零假设", "ling jia she", 0.0, 8);
        top.score = -10.0;
        let mut corrected = ranked("凌驾", "ling jia", 1.0, 8);
        corrected.score = -18.0;
        let mut result = vec![top, corrected];
        let prefix = vec![ranked("凌驾", "ling jia", 0.0, 7), ranked("令", "ling", 0.0, 4)];
        compose_candidates(&mut result, prefix, 10);
        let got: Vec<(&str, usize, f32)> = result
            .iter()
            .map(|c| (c.text.as_str(), c.consumed, c.features.typo_count))
            .collect();
        assert_eq!(got, [("零假设", 8, 0.0), ("凌驾", 7, 0.0), ("令", 4, 0.0)]);

        // 排第一的本身是纠错的（chaoxik 的「抄袭」，k 当成多按的键）：它是正经候选，不让给同字的句首词；
        // 后面同字的纠错词（超细）照样让给照着打的句首词
        let mut top = ranked("抄袭", "chao xi", 1.0, 7);
        top.score = -8.0;
        let mut other = ranked("超细", "chao xi", 1.0, 7);
        other.score = -15.0;
        let mut result = vec![top, other];
        let prefix = vec![
            ranked("抄袭", "chao xi", 0.0, 6),
            ranked("超细", "chao xi", 0.0, 6),
            ranked("抄", "chao", 0.0, 4),
        ];
        compose_candidates(&mut result, prefix, 10);
        let got: Vec<(&str, usize)> = result.iter().map(|c| (c.text.as_str(), c.consumed)).collect();
        assert_eq!(got, [("抄袭", 7), ("超细", 6), ("抄", 4)]);
    }

    #[test]
    fn a_corrected_head_word_does_not_take_the_second_slot() {
        // 第一名是纠错出来的长整句时，它的开头词也是纠错的，不放到第二位压照着打的整句
        let sentence = |text: &str, words: &[(&str, &str)], typos: f32, score: f64| {
            let mut c = ranked(text, "", typos, 8);
            c.words = words
                .iter()
                .map(|(t, p)| CandidateWord {
                    text: t.to_string(),
                    pinyin: p.to_string(),
                    freq: 1000.0,
                    known: true,
                })
                .collect();
            c.pinyin = words.iter().map(|w| w.1).collect::<Vec<_>>().join(" ");
            c.score = score;
            c
        };
        let corrected = sentence("借给妈妈", &[("借给", "jie gei"), ("妈妈", "ma ma")], 1.0, -10.0);
        let typed = sentence("记得给妈妈", &[("记得", "ji de"), ("给", "gei"), ("妈妈", "ma ma")], 0.0, -12.0);
        let mut head = ranked("借给", "jie gei", 1.0, 4);
        head.score = -11.0;
        let mut result = vec![corrected, typed];
        compose_candidates(&mut result, vec![head], 10);
        let texts: Vec<&str> = result.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts[1], "记得给妈妈", "{texts:?}");
    }

    #[test]
    fn fuzzy_word_goes_after_a_typed_whole_word() {
        // penyou：照着打的「喷油」是词库里的词，模糊音兜底的「朋友」排它后面
        let mut fuzzy = ranked("朋友", "pen you", 0.0, 6);
        fuzzy.features.fuzzy = true;
        fuzzy.score = -5.0;
        let mut typed = ranked("喷油", "pen you", 0.0, 6);
        typed.score = -9.0;
        let mut list = vec![fuzzy.clone(), typed.clone()];
        fuzzy_after_exact_word(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["喷油", "朋友"]);
        assert!(list[0].score >= list[1].score);

        // shengme：照着打只能两个字硬凑，模糊音的「什么」照旧排第一
        typed.words = ["生", "么"]
            .iter()
            .zip(["sheng", "me"])
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.into(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        let mut list = vec![fuzzy.clone(), typed.clone()];
        fuzzy_after_exact_word(&mut list);
        assert_eq!(list[0].text, "朋友");

        // 用户选过的模糊音词不挪
        typed = ranked("喷油", "pen you", 0.0, 6);
        fuzzy.features.history_use_count = 1.0;
        let mut list = vec![fuzzy, typed];
        fuzzy_after_exact_word(&mut list);
        assert_eq!(list[0].text, "朋友");
    }

    #[test]
    fn fuzzy_fallback_word_does_not_drop_the_typed_sentence() {
        // ninke 接着上文打：模糊音兜底加的「宁可」（ning ke）排第一时，照着打的「您 | 可」不能被当成硬凑的整句筛掉
        let mut fuzzy = ranked("宁可", "nin ke", 0.0, 5);
        fuzzy.features.fuzzy = true;
        fuzzy.score = -10.0;
        let mut typed = ranked("您可", "nin ke", 0.0, 5);
        typed.words = ["您", "可"]
            .iter()
            .zip(["nin", "ke"])
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.into(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        typed.score = -20.0;
        let mut result = vec![fuzzy.clone(), typed.clone()];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(result.iter().any(|c| c.text == "您可"), "照着打的整句被筛掉了");

        // 照着打的整词排第一时，差得多的硬凑整句照旧筛掉（你好 vs 泥 | 好）
        fuzzy.features.fuzzy = false;
        let mut result = vec![fuzzy, typed];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(!result.iter().any(|c| c.text == "您可"));
    }

    #[test]
    fn nnlm_picks_cap_scored_chars() {
        let long = "一二三四五六七八九十".repeat(4); // 40 个字
        let paths: Vec<BeamPath> = (0..8)
            .map(|i| {
                // 前四条只在最后一个字上不同（共用前缀，几乎不多算），后四条整句都不一样
                let text = if i < 4 {
                    format!("{long}{i}")
                } else {
                    format!("{i}{long}")
                };
                beam_path(&[(text.as_str(), "x", 0, 0, true)])
            })
            .collect();
        let order: Vec<usize> = (0..8).collect();
        // 41 + 1 + 1 + 1 = 44 个字，再来一条就 85 个，超过上限
        assert_eq!(nnlm_picks(&paths, &order, 8), vec![0, 1, 2, 3]);
        // 至少两条
        let order = vec![4, 5, 6];
        assert_eq!(nnlm_picks(&paths, &order, 8), vec![4, 5]);
        assert_eq!(nnlm_picks(&paths, &order, 1), vec![4]);
    }

    #[test]
    fn ltr_valid_reflects_ranker() {
        struct NullLtr;
        impl crate::rank::LtrModel for NullLtr {
            fn score(&self, _feature: &Feature) -> f32 {
                0.0
            }
        }
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t1000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let ranker = Arc::new(LinearRanker::default().with_ltr(Arc::new(NullLtr), 1.0));
        let e = Engine::new(lexicon, lm).with_ranker(ranker);
        let cands = e.input("xian");
        assert!(!cands.is_empty());
        assert_eq!(cands[0].features.ltr_valid, 1.0);
    }
}

#[cfg(test)]
mod peer_learning {
    use super::*;

    /// Windows 上每个应用进程各有一个引擎：A 学到的存盘后，开着的 B 读回来（不重开）就排到第一。
    #[test]
    fn another_engine_learning_merged_from_disk_ranks_first() {
        let tsv = "shi\t是\t1000\nshi\t时\t500\nshi\t事\t400\nshi\t十\t300\n";
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap());
            let lm: Arc<dyn LanguageModel> = Arc::new(lm::BigramLm::default());
            Engine::new(lexicon, lm)
        };
        let top = |e: &Engine| e.input("shi")[0].text.clone();
        let dir = std::env::temp_dir().join(format!("wowtype-peer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (user, history) = (dir.join("user.tsv"), dir.join("history.tsv"));

        let b = make();
        let first = top(&b);
        b.record_selection_with_pinyin(&first, Some("shi"));
        b.save_user_dict(&user).unwrap();
        b.save_history(&history).unwrap();

        let a = make();
        a.load_user_dict(&user).unwrap();
        a.load_history(&history).unwrap();
        for _ in 0..6 {
            let third = a.input("shi")[2].text.clone();
            a.record_selection_with_pinyin(&third, Some("shi"));
        }
        let learned = top(&a);
        assert_ne!(learned, first);
        a.save_user_dict(&user).unwrap();
        a.save_history(&history).unwrap();

        b.load_user_dict(&user).unwrap();
        b.load_history(&history).unwrap();
        assert_eq!(top(&b), learned);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A 里 Ctrl+Delete 忘掉的词：开着的 B 合并以后也忘了，B 存盘、A 再合并也不会回来；
    /// 之后在 B 里又选了（忘掉以后又要了），A 合并以后又有了。
    #[test]
    fn forgotten_word_stays_forgotten_across_engines() {
        let tsv = "ni hao\t你好\t1000\n";
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap());
            let lm: Arc<dyn LanguageModel> = Arc::new(lm::BigramLm::default());
            Engine::new(lexicon, lm)
        };
        let dir = std::env::temp_dir().join(format!("wowtype-forget-peer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (user, history) = (dir.join("user.tsv"), dir.join("history.tsv"));
        let save = |e: &Engine| {
            e.load_history(&history).ok();
            e.load_user_dict(&user).ok();
            e.save_user_dict(&user).unwrap();
            e.save_history(&history).unwrap();
        };
        let merge = |e: &Engine| {
            e.load_history(&history).unwrap();
            e.load_user_dict(&user).unwrap();
        };
        let has = |e: &Engine| e.user_words().iter().any(|(_, w, _)| w == "我特") || e.history_count("我特") > 0;

        let a = make();
        let b = make();
        a.add_user_word("wo te", "我特", 5000.0).unwrap();
        a.set_context("我特");
        a.record_selection("你好");
        a.record_selection("我特");
        save(&a);
        merge(&b);
        assert!(has(&b), "B 合并到了 A 学的词");

        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(a.forget_word("我特"));
        save(&a);
        assert!(std::fs::read_to_string(&history).unwrap().contains("f\t我特\t"), "忘掉的词写进输入习惯");
        merge(&b);
        assert!(!has(&b), "B 合并以后也忘了");
        assert_eq!(b.pair_count(), 0, "和它有关的搭配也去掉");
        save(&b);
        merge(&a);
        assert!(!has(&a), "B 存过以后 A 合并也不会回来");
        assert!(!std::fs::read_to_string(&user).unwrap().contains("我特"));

        // 选了又退格撤销：还算忘掉的
        let start = b.learn_mark();
        b.record_selection_with_pinyin("我特", Some("wo te"));
        let end = b.learn_mark();
        assert!(b.undo_learning(start, end));
        save(&b);
        merge(&a);
        assert!(!has(&a), "撤销了的那次不算又要了");

        // 忘掉以后在 B 里又选了：又要了，A 合并以后有了，忘掉的记录也不写了
        std::thread::sleep(std::time::Duration::from_millis(5));
        b.record_selection_with_pinyin("我特", Some("wo te"));
        save(&b);
        merge(&a);
        assert!(a.history_count("我特") > 0, "又选过的热度合并回来");
        assert!(!a.is_forgotten("我特"));
        assert!(!std::fs::read_to_string(&history).unwrap().contains("f\t我特\t"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn associate_filters_right_overlap_echo_and_uses_multi_tail_fallback() {
        let mut lex = MemoryLexicon::new();
        for (py, w) in [
            ("bang", "帮"),
            ("wo", "我"),
            ("kan", "看"),
            ("yi xia", "一下"),
            ("fa gei", "发给"),
            ("gei ni", "给你"),
            ("fa", "发"),
            ("ha", "哈"),
        ] {
            lex.insert(py, w, 100.0).unwrap();
        }
        let lm = lm::BigramLm::from_bigram_tsv_str(
            "帮我看\t哈\t5\n看\t一下\t20\n看\t发给\t15\n看\t给你\t12\n看\t发\t10\n",
        )
        .unwrap();
        let engine = Engine::new(Arc::new(lex), Arc::new(lm));

        // 多尾键合并：长尾键只有 1 条命中时，继续补齐短尾键
        let multi = engine.associate_with_right("你帮我看", "", "", 4);
        assert!(multi.contains(&"哈".to_string()));
        assert!(multi.contains(&"一下".to_string()));

        // 右文重叠与接缝重复过滤：right="给你了" 时过滤「给你」与以「给」结尾的「发给」，保留「发」
        let with_right = engine.associate_with_right("你帮我看", "", "给你了", 4);
        assert!(!with_right.contains(&"给你".to_string()));
        assert!(!with_right.contains(&"发给".to_string()));
        assert!(with_right.contains(&"发".to_string()));

        // 标点后不复读前句末尾词
        let after_punct = engine.associate_with_right("好的，", "", "", 8);
        assert!(!after_punct.contains(&"好的".to_string()));
    }

    #[test]
    fn associate_real_data_half_sentence_quality_and_latency() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../runtime/wowtype-data");
        if !data.join("lexicon.tsv").is_file()
            || !data.join("words.lm").is_file()
            || !data.join("nnlm.bin").is_file()
        {
            return;
        }
        let lex = Arc::new(MemoryLexicon::from_tsv_path_cached(data.join("lexicon.tsv")).unwrap());
        let lm = Arc::new(wordlm::WordLm::load(data.join("words.lm")).unwrap());
        let nnlm = Arc::new(nnlm::Nnlm::load(data.join("nnlm.bin")).unwrap());
        let engine = Engine::new(lex, lm);
        engine.set_nnlm(Some(nnlm));

        let cases = [
            "今天天气",
            "我准备去",
            "这个问题",
            "你帮我看",
            "明天下午",
            "不好意思我",
            "刚刚发现",
            "我觉得这个",
            "能不能帮我",
            "等一下我",
            "我把快递",
            "一会儿去",
            "这个功能",
            "好像有点",
            "麻烦你把",
            "我想问一下",
            "刚才说的",
            "如果没问题",
            "应该可以",
            "到时候再",
            "手机端预测",
            "改完之后",
            "你现在在",
            "昨天晚上",
            "这件事我",
            "预测还是不太准，主要是",
            "我已经把文件",
            "晚点发给",
        ];
        let mut total_ms = 0.0;
        for s in &cases {
            let t = std::time::Instant::now();
            let res = engine.associate(s, "", 8);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            total_ms += ms;
            assert!(!res.is_empty(), "empty predictions for {s}");
            eprintln!("[{:5.1}ms] {:<14} => {:?}", ms, s, res);
        }
        let avg_ms = total_ms / cases.len() as f64;
        eprintln!("Avg hybrid associate latency: {:.2}ms", avg_ms);

        // 关键半句话质量回归断言
        let tq = engine.associate("今天天气", "", 8);
        assert!(tq.iter().any(|w| w == "不错" || w == "很好" || w == "真好"), "tq={tq:?}");
        let bk = engine.associate("你帮我看", "", 8);
        assert!(bk.iter().any(|w| w == "一下" || w == "看"), "bk={bk:?}");
        let nw = engine.associate("如果没问题", "", 8);
        assert!(nw.iter().any(|w| w == "的话"), "nw={nw:?}");
        let xz = engine.associate("你现在在", "", 8);
        assert!(xz.iter().any(|w| w == "哪里" || w == "干嘛"), "xz={xz:?}");
        let bys = engine.associate("不好意思，", "", 8);
        assert!(!bys.contains(&"不好意思".to_string()), "bys={bys:?}");
        let mid_r = engine.associate_with_right("我把快递", "", "给你", 8);
        assert!(!mid_r.iter().any(|w| w.starts_with("给你")), "mid_r={mid_r:?}");
        let rich = engine.associate("今天天气", "", 24);
        assert!(rich.len() >= 14, "expected abundant predictions, got {}: {rich:?}", rich.len());
    }

    #[test]
    fn candidates_sorted_by_length_desc_down_to_single_letter() {
        let lex = MemoryLexicon::from_tsv_str(concat!(
            "wo\t我\t900000\n",
            "jin tian\t今天\t500000\n",
            "wan shang\t晚上\t500000\n",
            "yao\t要\t500000\n",
            "jia ban\t加班\t200000\n",
            "jin\t今\t300000\n",
            "ji\t几\t400000\n",
            "jiu\t就\t800000\n",
            "ni hao\t你好\t500000\n",
            "ni\t你\t900000\n",
            "men\t们\t800000\n",
        ))
        .unwrap();
        let mut e = Engine::new(Arc::new(lex), Arc::new(lm::BigramLm::new()));
        e.set_max_candidates(80);
        // 1. 全拼长句：严格按 consumed 降序，且包含多级句首前缀与单字母
        let long = e.input("wojintianwanshangyaojiaban");
        for w in long.windows(2) {
            assert!(
                w[0].consumed >= w[1].consumed,
                "length not monotonic: {}({}) before {}({})",
                w[0].text,
                w[0].consumed,
                w[1].text,
                w[1].consumed
            );
        }
        assert!(long.iter().any(|c| c.text == "我今天晚上要"));
        assert!(long.iter().any(|c| c.text == "我今天晚上"));
        assert!(long.iter().any(|c| c.text == "我今天"));

        // 2. 全拼两音节 jintian -> 今天(7) -> 今(3) -> 几(2) -> 就(1)
        let jt = e.input("jintian");
        for w in jt.windows(2) {
            assert!(w[0].consumed >= w[1].consumed, "jt not monotonic: {jt:?}");
        }
        assert!(jt.iter().any(|c| c.text == "今天" && c.consumed == 7));
        assert!(jt.iter().any(|c| c.text == "今" && c.consumed == 3));
        assert!(jt.iter().any(|c| c.text == "几" && c.consumed == 2));
        assert!(jt.iter().any(|c| c.text == "就" && c.consumed == 1));

        // 3. 九键 64426 (nihao) -> 你好(5) -> 你(2) -> 们(1)
        let t9 = e.try_t9_input("64426").unwrap();
        for w in t9.windows(2) {
            assert!(w[0].consumed >= w[1].consumed, "t9 not monotonic: {t9:?}");
        }
        assert!(t9.iter().any(|c| c.text == "你好" && c.consumed == 5));
        assert!(t9.iter().any(|c| c.text == "你" && c.consumed == 2));
        assert!(t9.iter().any(|c| c.text == "们" && c.consumed == 1));
    }

    #[test]
    fn exact_homophones_and_chars_always_precede_incomplete_completions() {
        let lex = lexicon::MemoryLexicon::from_tsv_str(concat!(
            "shi shi\t事实\t500000\n",
            "shi shi\t实时\t300000\n",
            "shi shi\t史诗\t600\n",
            "shi shi\t石狮\t200\n",
            "shi shang\t时尚\t900000\n",
            "shi shuo\t实说\t800000\n",
            "shi\t是\t9000000\n",
            "shi\t事\t5000000\n",
            "shi\t诗\t800\n",
            "shi\t狮\t300\n",
            "shuo\t说\t8000000\n",
            "shang\t上\t9000000\n",
        ))
        .unwrap();
        let mut e = Engine::new(Arc::new(lex), Arc::new(lm::BigramLm::new()));
        e.set_max_candidates(80);

        // 两音节：所有精确同音词（含低频史诗/石狮）必须排在尾音补全（时尚/实说）之前
        let list = e.input("shishi");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let pos = |w: &str| texts.iter().position(|&t| t == w);
        let p_ss = pos("史诗").expect("missing 史诗");
        let p_lion = pos("石狮").expect("missing 石狮");
        if let Some(p_comp) = pos("时尚") {
            assert!(p_ss < p_comp && p_lion < p_comp, "精确词被补全挤到后面: {texts:?}");
        }
        if let Some(p_comp) = pos("实说") {
            assert!(p_ss < p_comp && p_lion < p_comp, "精确词被补全挤到后面: {texts:?}");
        }

        // 单音节：所有本音节精确常用单字（含低频诗/狮）必须排在补全单字之前
        let single = e.input("shi");
        let stexts: Vec<&str> = single.iter().map(|c| c.text.as_str()).collect();
        let spos = |w: &str| stexts.iter().position(|&t| t == w);
        let p_shi = spos("诗").expect("missing 诗");
        let p_lion_c = spos("狮").expect("missing 狮");
        if let Some(p_comp) = spos("上") {
            assert!(p_shi < p_comp && p_lion_c < p_comp, "精确单字被补全挤到后面: {stexts:?}");
        }
    }

    #[test]
    fn route_a_stage1_jianpin_pin_subphrase_correction_and_rollback() {
        let make_engine = |tsv: &str| {
            let lex = lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap();
            Engine::new(Arc::new(lex), Arc::new(lm::BigramLm::new()))
        };
        let mut e = make_engine(concat!(
            "xia zhou yi\t下周一\t900000\n",
            "xian zai you\t现在又\t800000\n",
            "xiang zhe yang\t像这样\t5000\n",
            "shi li\t实例\t900000\n",
            "shi li\t实力\t500000\n",
            "jin tian\t今天\t900000\n",
            "qu\t去\t900000\n",
            "chi fan\t吃饭\t900000\n",
            "zhen\t真\t900000\n",
            "bu cuo\t不错\t900000\n",
            "xing\t星\t500000\n",
            "lan\t澜\t100000\n",
            "ge\t阁\t100000\n",
            "dian nao\t电脑\t900000\n",
            "di\t第\t900000\n",
            "ao\t傲\t500000\n",
            "ming tian\t明天\t900000\n",
            "shang wu\t上午\t900000\n",
            "ming ti\t命题\t500000\n",
            "mei wen ti\t没问题\t900000\n",
            "mei\t没\t900000\n",
        ));
        e.set_max_candidates(20);
        e.load_english_str("Ann\tann\nanswer\tanswer\nwent\twent\n");
        let t0 = now_ms().saturating_sub(1_000_000);

        // 1. 简拼选词置顶（模拟真实 UI 传回简拼读音 "x z y" 选非首位词「像这样」）+ history.tsv 持久化往返
        let before_xzy = e.input_at("xzy", t0);
        assert_ne!(before_xzy[0].text, "像这样");
        let chosen_xzy = before_xzy
            .iter()
            .find(|c| c.text == "像这样")
            .cloned()
            .expect("xzy 应召回像这样");
        e.record_selection_for_input_at(
            Some("xzy"),
            &chosen_xzy.text,
            Some(&chosen_xzy.pinyin),
            t0 + 500,
        );
        let after_xzy = e.input_at("xzy", t0 + 1000);
        assert_eq!(after_xzy[0].text, "像这样", "简拼选过一次应直接置顶: {after_xzy:?}");

        // 1b. 简拼词位于扩展词库且初次未进入前 max_candidates（非静态简拼优先词）：选过一次后仍应召回并置顶
        let mut e_extra = make_engine(concat!(
            "xia zhou yi\t下周一\t900000\n",
            "xian zai you\t现在又\t800000\n",
            "xiang zhe yang\t像这样\t700000\n",
            "xian zai yao\t现在要\t600000\n",
        ));
        e_extra.set_max_candidates(3);
        e_extra.lexicon().set_extra_tsv("xiao zhi yun\t小智云\t30000\n");
        let init_xzy = e_extra.input_at("xzy", t0);
        assert!(
            !init_xzy.iter().any(|c| c.text == "小智云"),
            "初次应不在前 3: {init_xzy:?}"
        );
        e_extra.record_selection_with_pinyin_at("小智云", Some("xiao zhi yun"), t0 + 100);
        let pinned_xzy = e_extra.input_at("xzy", t0 + 200);
        assert_eq!(
            pinned_xzy.first().map(|c| c.text.as_str()),
            Some("小智云"),
            "扩展词库简拼词未入前 N 时选过一次也应召回置顶: {pinned_xzy:?}"
        );

        // 2. 长句自动拆出未登录 3 字子词（星澜阁），第二次出现自动进用户词库
        e.record_selection_with_pinyin_at(
            "今天去星澜阁吃饭",
            Some("jin tian qu xing lan ge chi fan"),
            t0 + 2000,
        );
        assert!(e.is_new_word("星澜阁"), "长句首次出现应将「星澜阁」记为候选新词");
        e.record_selection_with_pinyin_at(
            "星澜阁真不错",
            Some("xing lan ge zhen bu cuo"),
            t0 + 3000,
        );
        assert_eq!(
            e.input_at("xinglange", t0 + 4000)[0].text,
            "星澜阁",
            "第二次在长句出现应自动入用户词库"
        );

        // 3. 退格改选持久化纠偏 + history.tsv 往返（超过 90 秒仍优先正确词）
        e.record_selection_with_pinyin_at("实例", Some("shi li"), t0 + 5000);
        e.record_selection_with_pinyin_at("实例", Some("shi li"), t0 + 6000);
        e.record_backspace_rejection_at("shili", "实例", t0 + 7000);
        e.record_selection_with_pinyin_at("实力", Some("shi li"), t0 + 8000);

        let dir = std::env::temp_dir().join(format!("wowtype_stage1_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let hist = dir.join("history.tsv");
        e.save_history(&hist).unwrap();
        let saved = std::fs::read_to_string(&hist).unwrap();
        assert!(saved.contains("k\txzy\t像这样\t"), "应写出 k 行: {saved}");
        assert!(saved.contains("r\t实例\t"), "应写出 r 行: {saved}");
        assert!(saved.contains("c\t实例\t实力\t"), "应写出 c 行: {saved}");

        // 重建引擎加载历史，10 分钟后纠偏与简拼置顶均应生效
        let mut e2 = make_engine(concat!(
            "xia zhou yi\t下周一\t900000\n",
            "xian zai you\t现在又\t800000\n",
            "xiang zhe yang\t像这样\t5000\n",
            "shi li\t实例\t900000\n",
            "shi li\t实力\t500000\n",
        ));
        e2.set_max_candidates(20);
        e2.load_history(&hist).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(e2.input_at("xzy", t0 + 600_000)[0].text, "像这样");
        assert_eq!(e2.input_at("shili", t0 + 600_000)[0].text, "实力");

        // 4. 连续跳过首位用户词 -> 累计 user_word_rollback_score 并让位
        let mut e3 = make_engine("shi li\t实例\t900000\nshi li\t实力\t500000\n");
        e3.set_max_candidates(20);
        e3.record_selection_with_pinyin_at("实例", Some("shi li"), t0);
        e3.record_selection_with_pinyin_at("实例", Some("shi li"), t0 + 1000);
        for i in 0..4 {
            let _ = e3.input_at("shili", t0 + 5000 + i * 2000);
            e3.record_selection_with_pinyin_at("实力", Some("shi li"), t0 + 6000 + i * 2000);
        }
        let after_rb = e3.input_at("shili", t0 + 20_000);
        assert_eq!(after_rb[0].text, "实力");
        let rb = after_rb
            .iter()
            .find(|c| c.text == "实例")
            .map(|c| c.features.user_word_rollback_score)
            .unwrap_or(0.0);
        assert!(rb > 0.0, "被连续跳过后应有正回滚分: {rb}");

        // 5. 中英混排护栏：普通小写 3 字母英文（Ann）和弱前缀（answer/went）不得劫持中文
        let dn: Vec<String> = e.input("diannao").into_iter().map(|c| c.text).collect();
        assert_eq!(dn[0], "电脑", "{dn:?}");
        assert!(!dn.iter().any(|t| t.contains("Ann")), "不应拆出第Ann傲: {dn:?}");
        assert_eq!(e.input("mingtiansw")[0].text, "明天上午");
        assert_eq!(e.input("meiwent")[0].text, "没问题");

        // 6. 审查回归：无关等长词退格改口（你好 -> 退格 -> 谢谢）不得写入脏纠偏 c/k 行
        let mut e4 = make_engine("ni hao\t你好\t900000\nxie xie\t谢谢\t900000\nshi li\t实例\t900000\nshi li\t实力\t500000\n");
        e4.set_max_candidates(20);
        e4.record_backspace_rejection_at("nihao", "你好", t0);
        e4.record_selection_for_input_at(Some("xiexie"), "谢谢", Some("xie xie"), t0 + 1000);
        let dir4 = std::env::temp_dir().join(format!("wowtype_stage1_p0_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir4);
        let hist4 = dir4.join("history.tsv");
        e4.save_history(&hist4).unwrap();
        let saved4 = std::fs::read_to_string(&hist4).unwrap();
        let _ = std::fs::remove_dir_all(&dir4);
        assert!(!saved4.contains("c\t你好\t谢谢"), "无关等长改口不得记脏 c 行: {saved4}");
        assert!(!saved4.contains("k\tnihao\t谢谢"), "无关等长改口不得记脏 k 行: {saved4}");

        // 7. 审查回归：互逆纠偏（实例->实力 后又反向 实力->实例）必须按新方向覆盖，不反跳
        e4.record_backspace_rejection_at("shili", "实例", t0 + 2000);
        e4.record_selection_for_input_at(Some("shili"), "实力", Some("shi li"), t0 + 3000);
        assert_eq!(e4.input_at("shili", t0 + 100_000)[0].text, "实力");
        e4.record_backspace_rejection_at("shili", "实力", t0 + 105_000);
        e4.record_selection_for_input_at(Some("shili"), "实例", Some("shi li"), t0 + 106_000);
        assert_eq!(e4.input_at("shili", t0 + 250_000)[0].text, "实例");

        // 8. 审查回归：全局高频词（未在 xzy 键下选过）不得压死用户在 xzy 键下点选的简拼词
        let mut e5 = make_engine("xia zhou yi\t下周一\t900000\nxian zhe yang\t先这样\t5000\n");
        e5.set_max_candidates(20);
        for i in 0..8 {
            e5.record_selection_for_input_at(Some("xiazhouyi"), "下周一", Some("xia zhou yi"), t0 + i * 100);
        }
        e5.record_selection_for_input_at(Some("xzy"), "先这样", Some("x z y"), t0 + 5000);
        assert_eq!(e5.input_at("xzy", t0 + 6000)[0].text, "先这样");
    }

    fn make_engine(tsv: &str) -> Engine {
        let lex = lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap();
        Engine::new(Arc::new(lex), Arc::new(lm::BigramLm::new()))
    }

    #[test]
    fn skipping_unlearned_high_freq_single_char_does_not_write_rollback() {
        let e = make_engine("de\t的\t486361189\nde\t得\t1000840\n");
        let now = 2_000_000_u64;
        // 首次输入 de，快照首位是未学过的「的」；用户直接改选「得」
        let cands = e.input_at("de", now);
        assert_eq!(cands[0].text, "的");
        e.record_selection_for_input_at(Some("de"), "得", Some("de"), now + 1000);

        // 不在 history 中的高频单字「的」不应被写入 r 惩罚
        let rb = e.rollbacks.read().unwrap();
        assert!(
            !rb.contains_key("的"),
            "单次跳过未学过的单字「的」不得写 rollbacks: {:?}",
            *rb
        );
    }

    #[test]
    fn sensitive_input_and_t9_skip_snapshot_and_last_words() {
        let e = make_engine("ni hao\t你好\t900000\nshi jie\t世界\t800000\n");
        // 先跑一次普通输入填充 last_words
        let _ = e.try_input("nihao").unwrap();
        assert!(e.last_words.read().unwrap().contains_key("你好"));
        e.clear_query_snapshot();

        // 敏感普通输入与敏感 T9 输入不应写入 last_query_snapshot，也不应写入新词到 last_words
        let _ = e.try_input_sensitive("shijie").unwrap();
        assert!(e.last_query_snapshot.read().unwrap().is_none());
        assert!(!e.last_words.read().unwrap().contains_key("世界"));

        let _ = e.try_t9_input_sensitive("744543").unwrap();
        assert!(e.last_query_snapshot.read().unwrap().is_none());
        assert!(!e.last_words.read().unwrap().contains_key("世界"));
    }

    #[test]
    fn engine_setters_are_thread_safe_via_shared_ref() {
        let e = Arc::new(make_engine("zhong guo\t中国\t900000\nzong guo\t总过\t100\n"));
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let eng = Arc::clone(&e);
                std::thread::spawn(move || {
                    for step in 0..20 {
                        eng.set_fuzzy((i + step) % 2 == 0);
                        eng.set_max_candidates(5 + (step % 5));
                        eng.set_beam_size(8 + (step % 4));
                        let _ = eng.input("zongguo");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    }
}
