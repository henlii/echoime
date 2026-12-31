/*
 * WowType Rust 核心的 C ABI。
 *
 * 生命周期：
 * - wowtype_engine_new 成功返回句柄，必须用 wowtype_engine_free 释放；
 * - wowtype_engine_input 返回的候选句柄必须用 wowtype_candidates_free 释放；
 * - 返回的字符串指针在对应句柄释放前有效（错误串在下一次 API 调用前有效）。
 */
#ifndef WOWTYPE_CORE_H
#define WOWTYPE_CORE_H

#include <stddef.h>
#include <stdint.h>

/* 接口版本（不是 WowType 的版本）。同一个主版本里只加函数、只在结构体末尾加字段；
 * 删函数或改参数含义时升主版本。外壳启动时用 wowtype_abi_version() 比对主版本。
 * 规则见 docs/ABI.md。 */
#define WOWTYPE_ABI_VERSION_MAJOR 1
#define WOWTYPE_ABI_VERSION_MINOR 23

#ifdef __cplusplus
extern "C" {
#endif

/* 编进库里的接口版本：主版本 * 1000 + 次版本。 */
int wowtype_abi_version(void);

typedef struct WowtypeEngineHandle WowtypeEngineHandle;
typedef struct WowtypeCandidates WowtypeCandidates;

/* 创建引擎；bigram_tsv_path 可为 NULL 或空串。失败返回 NULL。 */
WowtypeEngineHandle *wowtype_engine_new(const char *lexicon_tsv_path,
                                        const char *bigram_tsv_path);

/* 释放引擎。 */
void wowtype_engine_free(WowtypeEngineHandle *engine);

/* 设置 beam size；成功返回 0，失败返回 -1。 */
int wowtype_engine_set_beam_size(WowtypeEngineHandle *engine, unsigned int beam_size);

/* 每次输入最多返回多少个整句候选（句首词候选另算）。返回 0 成功。 */
int wowtype_engine_set_max_candidates(WowtypeEngineHandle *engine, unsigned int max_candidates);

/* 设置每次按键用 NNLM 重排前几条整句候选（0 表示关闭，桌面默认 10，移动端建议 3）。返回 0 成功。 */
int wowtype_engine_set_nnlm_rerank(WowtypeEngineHandle *engine, unsigned int limit);

/* 设置联想预测的 NNLM 多字束搜索最大步数（1..=4，桌面默认 4，移动端建议 2）。返回 0 成功。 */
int wowtype_engine_set_associate_beam_depth(WowtypeEngineHandle *engine, unsigned int depth);

/* 配置可选云/端自配 LLM 候选重排（ABI 1.22 起，默认关闭）。
 * enabled=0 关闭；enabled!=0 时要求 base_url 为合法 http:// 或 https:// 地址且 model 非空，否则返回 -1（原配置不动）。
 * timeout_ms 传 0 使用默认 200 ms（有效范围 50..=800 ms）。密码/敏感输入框须通过 Session 传入 WOWTYPE_KEY_HINT_NO_LEARN 避免外发。
 * 返回 0 成功，-1 失败。 */
int wowtype_engine_set_cloud_rerank(WowtypeEngineHandle *engine, int enabled,
                                    const char *base_url, const char *model,
                                    const char *api_key, unsigned int timeout_ms);

/* 开关按错键纠错（相邻键、两键按反、多按/漏按），默认开。返回 0 成功。 */
int wowtype_engine_set_typo_correction(WowtypeEngineHandle *engine, int on);

/* 是否也出 CJK 扩展 B 区及以后的单字（ABI 1.9 起），默认不出：常见中文字体都没有这些字，
 * 列出来是方块。通用规范汉字表里的扩展区字和含这些字的词不受影响。返回 0 成功。 */
int wowtype_engine_set_rare_ext_chars(WowtypeEngineHandle *engine, int on);

/* 载入英文词表（每行一个词，或 rime 的 en.dict.yaml）。
 * 载入后输入已知英文词（hello、github）时英文排在前面。返回累计词条数，失败返回 -1。 */
int wowtype_engine_load_english(WowtypeEngineHandle *engine, const char *path);

/* 载入字级神经语言模型（微信输入法的 nlrgpt2_nnlm.bin，或 WowType 自己的），
 * 用来给整句候选重排。返回字表大小，失败返回 -1。 */
int wowtype_engine_load_nnlm(WowtypeEngineHandle *engine, const char *path);

/* 只检查 path 是不是读得出来的字级神经语言模型（不载入任何引擎）：返回字表大小，读不出来返回 -1
 * （原因见 wowtype_last_error）。设置界面导入微信输入法的模型前用它试解析，不看版本号。（1.11） */
int wowtype_nnlm_check(const char *path);

/* 混上用户自己训的领域词级模型（wowtype-lmbuild 生成，和 words.lm 同格式），path 为 NULL/空串时去掉；
 * 再调一次是换掉上一个，不会叠着混。返回 0 成功，-1 失败（原来的不动）。（1.10） */
int wowtype_engine_set_domain_lm(WowtypeEngineHandle *engine, const char *path);

/* 开关模糊音（z/zh、c/ch、s/sh、an/ang、en/eng、in/ing）。返回 0 成功。 */
int wowtype_engine_set_fuzzy(WowtypeEngineHandle *engine, int on);
/* 打开的模糊音分组（位掩码）：1 z/zh，2 c/ch，4 s/sh，8 n/l，16 f/h，32 r/l，
 * 64 an/ang，128 en/eng，256 in/ing，512 ian/iang，1024 uan/uang，2048 un/ong。
 * 默认 1|2|4|64|128|256|512|1024。 */
int wowtype_engine_set_fuzzy_groups(WowtypeEngineHandle *engine, unsigned int groups);

/* 开关双拼。返回 0 成功。 */
int wowtype_engine_set_shuangpin(WowtypeEngineHandle *engine, int on);

/* 选双拼方案：ziranma xiaohe microsoft sogou abc ziguang pinyinjiajia（也认中文名）。
 * 返回 0 成功，-1 不认识。 */
int wowtype_engine_set_shuangpin_scheme(WowtypeEngineHandle *engine, const char *name);

/* 双拼的简拼（1.15 起），默认开：每个键都是声母时（sm、自然码的 vg）也当成只打了声母的简拼
 * （什么、中国）。同样的键按双拼也读得通、有词时（小鹤的 zg 是 zeng），双拼读出来的排在前面，
 * 简拼的词只往后加。返回 0 成功。 */
int wowtype_engine_set_shuangpin_abbrev(WowtypeEngineHandle *engine, int on);

/* 这个双拼方案有没有用分号键（微软、搜狗、紫光的 ing）。 */
int wowtype_shuangpin_uses_semicolon(const char *name);

/* 双拼时编辑区显示的全拼：vsgo -> zhong'guo；没开双拼返回 NULL。
 * 返回的串在同一线程下一次调用本函数或 wowtype_segment_input 前有效。 */
const char *wowtype_engine_shuangpin_display(const WowtypeEngineHandle *engine, const char *input);

/* 开关繁体输出。返回 0 成功。 */
int wowtype_engine_set_traditional(WowtypeEngineHandle *engine, int on);

/* 载入简繁映射表（简体<TAB>繁体）。返回条目数，失败返回 -1。 */
int wowtype_engine_load_conversion(WowtypeEngineHandle *engine, const char *path);

/* 载入五笔码表（ABI 1.10 起；数据目录里的 wubi86.tsv，码<TAB>词<TAB>频次），替换上一次载入的。
 * 返回条数，失败返回 -1（原来载入的不动）。选了五笔（WowtypeSessionConfig.wubi）才要载入；
 * 没载入时五笔会话照全拼打，候选框上方提示没有码表。 */
int wowtype_engine_load_wubi(WowtypeEngineHandle *engine, const char *path);

/* ASCII 标点转中文标点；未收录返回 NULL。指针在下一次调用前有效。 */
const char *wowtype_fullwidth_punct(int ascii_codepoint);

/* 按标点样式转换：style 0 全角、1 半角；prev 是光标前一个字符（不知道传 0）。
 * 返回 NULL 表示原样上屏这个 ASCII 字符（半角样式、数字写法里的符号）。 */
const char *wowtype_punct(int ascii_codepoint, int style, int prev_codepoint);

/* 中英文之间自动补空格（ABI 1.2 起）：prev 是光标前一个字，next 是要上屏的第一个字；
 * flags 1 = 汉字和字母之间、2 = 汉字和数字之间。要在两者之间补一个空格返回 1，否则 0。
 * 只看这一处边界，词里原有的字母（T恤、卡拉OK）不拆。 */
int wowtype_autospace(int prev_codepoint, int next_codepoint, int flags);

/* 全部内置符号（ABI 1.2 起），结果用 wowtype_candidates_* 读取并释放。 */
WowtypeCandidates *wowtype_symbol_list(void);

/* 剪贴板历史（ABI 1.2 起）：只在内存里，最多 20 条，最新的在前，重复的挪到最前。
 * remember 记下一条（空白、超过 16 KB 的不记），记下返回 1；history 用 wowtype_candidates_*
 * 读取并释放。输入法自己拿不到系统剪贴板，由外壳把看到的文字交进来。 */
int wowtype_clipboard_remember(const char *text);
WowtypeCandidates *wowtype_clipboard_history(void);
void wowtype_clipboard_clear(void);

/* 自定义词（常用语）按 custom.tsv 的顺序（ABI 1.2 起）：text 是词（转义原样显示），
 * pinyin 是编码，wowtype_candidates_commit 是上屏的文字（\n 换成了换行）。 */
WowtypeCandidates *wowtype_engine_custom_phrases(const WowtypeEngineHandle *engine);

/* 符号检索（拼音/中文名前缀），结果用 wowtype_candidates_* 读取并释放。 */
WowtypeCandidates *wowtype_symbol_search(const char *query, size_t limit);

/* 打字时的 emoji 推荐。text 是首选候选的文字；结果的 text 是显示文字，
 * 上屏用 wowtype_candidates_commit（整个词对上时只有 emoji，句尾对上时是整句 + emoji）。 */
WowtypeCandidates *wowtype_emoji_recommend(const char *text, size_t limit);

/* 候选正好是数字字（零到十）时对应的按键 emoji（「八」-> 8️⃣），别的返回 NULL。
 * 返回静态字符串，不用释放。 */
const char *wowtype_emoji_keycap(const char *text);

/* 日期、时间候选：key 是 riqi / shijian / xingqi / date / time（可带隔音符）；时间按本地时区，
 * weekday 0 = 星期日。不是触发词时返回空列表。 */
WowtypeCandidates *wowtype_datetime_candidates(const char *key, int year, int month, int day,
                                               int hour, int minute, int second, int weekday);

/* V 模式计算器：expr 是 v 后面的算式（1+2*3）。算得出来时给「结果」「算式=结果」，
 * 没写完时只给算式本身。 */
WowtypeCandidates *wowtype_calc_candidates(const char *expr);

/* 表情面板搜索。query 为空给全部 emoji；否则按拼音（经引擎转成中文词）、英文、
 * 符号名一起找。engine 可为 NULL。 */
WowtypeCandidates *wowtype_engine_emoji_search(const WowtypeEngineHandle *engine,
                                               const char *query, size_t limit);

/* 记录一次选词，参与历史排序特征。返回 0 成功，-1 失败。 */
int wowtype_engine_record_selection(WowtypeEngineHandle *engine, const char *word);

/* 记录选词并带上拼音：选够次数后自动加入用户词库。pinyin 可为 NULL。 */
int wowtype_engine_record_selection_ex(WowtypeEngineHandle *engine,
                                       const char *word, const char *pinyin);

/* 设置光标前文本，参与上下文 bigram 与神经语言模型特征。返回 0 成功，-1 失败。 */
int wowtype_engine_set_context(WowtypeEngineHandle *engine, const char *text);

/* 设置光标后文本（右文），参与双向上下文重排。返回 0 成功，-1 失败。 */
int wowtype_engine_set_right_context(WowtypeEngineHandle *engine, const char *text);

/* 用户词库 */
int wowtype_engine_add_user_word(WowtypeEngineHandle *engine, const char *pinyin,
                                 const char *word);
int wowtype_engine_remove_user_word(WowtypeEngineHandle *engine, const char *word);
/* 存用户词库，返回 0 成功，-1 失败。1.7 起空的也写（只有注释行），以前空的时候返回 -1。 */
int wowtype_engine_save_user_dict(WowtypeEngineHandle *engine, const char *path);
int wowtype_engine_load_user_dict(WowtypeEngineHandle *engine, const char *path);
/* 自定义词（设置里添加的，custom.tsv：拼音<TAB>词[<TAB>频次]）：整体替换上一次读到的，
 * 文件不存在就清空；不写回用户词库。返回收下的条数，-1 表示出错。 */
int wowtype_engine_load_custom_words(WowtypeEngineHandle *engine, const char *path);

/* 只读分类词库 / 热词表（拼音<TAB>词[<TAB>频次]）：整体替换上一次读到的，
 * 路径为空或文件不存在就清空；不写回用户词库。返回收下的条数，-1 表示出错。 */
int wowtype_engine_load_extra_dict(WowtypeEngineHandle *engine, const char *path);

/* 用户输入习惯：选过的词的热度（30 天半衰期）和词搭配（上一个词 -> 这个词），
 * 参与排序，存成 TSV。save 返回 0 成功；load 返回条数，-1 表示出错。
 * 1.13 起 load 和引擎里已有的合并：同一个词、同一个搭配留最近用过的那份（新建的引擎上读和以前一样）。
 * load_user_dict 本来就是加进去（并集），1.13 起已经有的词留大的那个频次。几个进程各有一个引擎时（Windows），
 * 文件变了就读回来合并（别人存的、自己存的都行，不会往回改）。 */
int wowtype_engine_save_history(WowtypeEngineHandle *engine, const char *path);
int wowtype_engine_load_history(WowtypeEngineHandle *engine, const char *path);

/* 后台存盘（1.11）：上面两个 save 在调用的线程上写完才返回（先写临时文件、刷到盘上再改名，要等两次 fsync），
 * 别在按键的线程上用。_async 只在锁里抄一份要写的数据就返回，引擎自己的一个线程去写（写法和同步的一样）；
 * 同一个文件还没开始写时，后来的那份顶掉前面的（连着的几次合并成一次）。返回 0 交出去了，-1 参数不对。
 * 同步的 save 会先等后台排着的写完，不会被后写的旧数据盖掉。 */
int wowtype_engine_save_user_dict_async(WowtypeEngineHandle *engine, const char *path);
int wowtype_engine_save_history_async(WowtypeEngineHandle *engine, const char *path);
/* 等后台存盘写完（1.11）：timeout_ms 小于 0 一直等，否则最多等这么久（0 只看一眼）。返回 0 都写完了、
 * 上次调用以后交的都写成了；1 还没写完；-1 上次调用以后有写失败的（原因在 wowtype_last_error，只报一次）。
 * 进程退出、外壳析构、换词库（新引擎要读这些文件）前调一次 -1；wowtype_engine_free 也会先写完再释放。 */
int wowtype_engine_save_wait(WowtypeEngineHandle *engine, int timeout_ms);

/* 输入拼音串；失败返回 NULL。 */
WowtypeCandidates *wowtype_engine_input(WowtypeEngineHandle *engine, const char *input);

/**
 * 基于上一词的预测（预测词库）。
 * 成功返回候选集合（text 为预测词，score 为对数概率），必须 wowtype_candidates_free；
 * 失败返回 NULL，用 wowtype_last_error 取原因。
 */
WowtypeCandidates *wowtype_engine_predict_next(const WowtypeEngineHandle *engine,
                                               const char *prev_word,
                                               size_t limit);

/* 结合光标前文（before）与光标后文（right）的神经联想预测；结果用 wowtype_candidates_free 释放。 */
WowtypeCandidates *wowtype_engine_associate(const WowtypeEngineHandle *engine,
                                            const char *before,
                                            const char *just,
                                            const char *right,
                                            size_t limit);

/* 候选数量。 */
size_t wowtype_candidates_len(const WowtypeCandidates *candidates);

/* 候选文本（UTF-8，NUL 结尾）；索引越界返回 NULL。 */
const char *wowtype_candidates_text(const WowtypeCandidates *candidates, size_t index);

/* 候选分数；索引越界返回 0。 */
double wowtype_candidates_score(const WowtypeCandidates *candidates, size_t index);

/* 候选拼音（空格分隔音节，纠错后的写法），可传给 record_selection_ex；
 * 预测/符号结果为空串，越界返回 NULL。 */
const char *wowtype_candidates_pinyin(const WowtypeCandidates *candidates, size_t index);

/* 候选用掉了输入的多少字节。等于输入长度是整句候选；小于时是句首词候选，
 * 上屏后应把 input + consumed 之后的部分留在编辑区继续输入。越界返回 0。 */
size_t wowtype_candidates_consumed(const WowtypeCandidates *candidates, size_t index);

/* 选中后上屏的文字（emoji 推荐可能和显示的不同），其他候选等于 text。越界返回 NULL。 */
const char *wowtype_candidates_commit(const WowtypeCandidates *candidates, size_t index);

/* 释放候选集合。 */
void wowtype_candidates_free(WowtypeCandidates *candidates);

/* 编辑区显示用：按候选拼音（空格分隔，wowtype_candidates_pinyin）给输入分词，
 * hengxiang + "heng xiang" -> heng'xiang。保留用户打的字母（大小写、按错的键）。
 * 切不了（英文、双拼、差得太多）返回 NULL；返回的串在同一线程下一次调用前有效。 */
const char *wowtype_segment_input(const char *input, const char *pinyin);

/* 自定义词的编码整理（设置界面加词、导入用，规则在核心里一份）：pinyin_only 非 0 时只认拼音，
 * Ni Hǎo、nihao、ni'hao、ni3hao3 -> "ni hao"，ü、u:、u 加分音符写成 v，单独的 r 是儿化；
 * 否则不是拼音但全是字母的（mail）也行，去掉隔音符、小写。不合法返回 NULL；
 * 返回的串在同一线程下一次调用本函数或 wowtype_guess_pinyin 前有效。（1.10） */
const char *wowtype_custom_code(const char *text, int pinyin_only);

/* 在词库原文（lexicon 起 len 个字节，拼音<TAB>词<TAB>频次，一行一条）里猜 word 的拼音，
 * 设置界面加词时自动填编码：整个词有就取频次最高的那条，没有就一个字一个字找，结果整理成
 * 空格分开的音节。猜不出（有词库里没有的字、英文）返回 NULL；返回的串在同一线程下一次调用
 * 本函数或 wowtype_custom_code 前有效。（1.10） */
const char *wowtype_guess_pinyin(const char *lexicon, size_t len, const char *word);

/* 最近一次错误信息，可能为空串。 */
const char *wowtype_last_error(void);

/* 版本号，例如 0.1.0。 */
const char *wowtype_version(void);

/*
 * 语音输入（核心带 voice 特性编译时才有，默认带）。
 *
 * 识别用微信输入法的离线模型：不随软件分发，由用户在设置界面（wowtype-config）里下载到
 * model_dir；这里只读不下载，第一次按热键时读进内存，之后常驻。没有模型时按热键，
 * poll 返回 WOWTYPE_VOICE_ERROR（文本是去设置里下载的提示），model_state 返回
 * WOWTYPE_VOICE_MODEL_MISSING。所有函数都不阻塞：开麦克风、读模型、解码都在后台线程。
 *
 * 用法：热键按下/松开调 key_down/key_up；录音期间每几十毫秒调一次 poll，
 * 按返回的状态显示提示或上屏 wowtype_voice_text。
 * 按住超过 300ms 松开即结束；更短算点按，继续听到静音 1.5 秒（wowtype_voice_set_silence_timeout 可改）
 * 或再按一次热键。单次最长录 2 分钟，到了照常出结果。
 * 设了环境变量 WOWTYPE_VOICE_WAV 时不开麦克风，改读这个 WAV 文件（测试用）。
 */
typedef struct WowtypeVoice WowtypeVoice;

enum {
    WOWTYPE_VOICE_IDLE = 0,
    WOWTYPE_VOICE_LISTENING = 1,   /* 正在听；文本是中间结果（可能为空） */
    WOWTYPE_VOICE_RECOGNIZING = 2, /* 录完了，正在出最终结果 */
    WOWTYPE_VOICE_RESULT = 3,      /* 最终结果，文本即要上屏的字；只返回一次 */
    WOWTYPE_VOICE_ERROR = 4,       /* 出错或没听清，文本是原因；只返回一次 */
};

enum {
    WOWTYPE_VOICE_MODEL_NONE = 0,
    WOWTYPE_VOICE_MODEL_DOWNLOADING = 1, /* 不再返回：模型改在设置界面里下载 */
    WOWTYPE_VOICE_MODEL_LOADING = 2,
    WOWTYPE_VOICE_MODEL_READY = 3,
    WOWTYPE_VOICE_MODEL_FAILED = 4,
    WOWTYPE_VOICE_MODEL_MISSING = 5, /* 按了热键，但模型还没下载 */
};

/* model_dir 为 NULL/空串时用 ~/.local/share/wowtype/wtlocal。
 * 核心不带 voice 特性编译时返回 NULL（其余函数接受 NULL，什么也不做）。 */
WowtypeVoice *wowtype_voice_new(const char *model_dir);
void wowtype_voice_free(WowtypeVoice *voice);
void wowtype_voice_key_down(WowtypeVoice *voice);
void wowtype_voice_key_up(WowtypeVoice *voice);
/* 丢掉这次说的话（Esc、切走输入框）。 */
void wowtype_voice_cancel(WowtypeVoice *voice);
/* 返回 WOWTYPE_VOICE_*。 */
int wowtype_voice_poll(WowtypeVoice *voice);
/* 上一次 poll 对应的文本；下一次 poll 或释放前有效。 */
const char *wowtype_voice_text(const WowtypeVoice *voice);
/* 正在听时最近的音量，0–100（画波形用）。 */
int wowtype_voice_level(const WowtypeVoice *voice);
/* 返回 WOWTYPE_VOICE_MODEL_*。 */
int wowtype_voice_model_state(const WowtypeVoice *voice);
/* 松开热键后还在听（点按模式）时返回 1。 */
int wowtype_voice_is_tap(const WowtypeVoice *voice);
/* 点按说话时没声音多久自动结束，毫秒（1.16 起），默认 1500。0 是不因静音结束：只有再按一次热键
 * （或 cancel、到了单次最长录音 2 分钟）才结束。长按说话不受影响。正在听时改了也马上生效。 */
void wowtype_voice_set_silence_timeout(WowtypeVoice *voice, unsigned int ms);

/*
 * 互译：调用户配置的大模型（OpenAI 格式 chat/completions，流式）把原文译成外文，
 * 原文不是中文时译成简体中文。网络请求交给系统的 curl，在后台线程里跑；
 * 下面的函数都不阻塞。用法：原文变了调 start，之后每几十毫秒 poll 一次，
 * 显示 wowtype_translate_text（流式输出时边写边变）。
 */
typedef struct WowtypeTranslator WowtypeTranslator;

enum {
    WOWTYPE_TRANSLATE_IDLE = 0,
    WOWTYPE_TRANSLATE_RUNNING = 1, /* 请求中；可能已有一部分译文 */
    WOWTYPE_TRANSLATE_DONE = 2,
    WOWTYPE_TRANSLATE_ERROR = 3,   /* wowtype_translate_error 是给用户看的原因 */
};

WowtypeTranslator *wowtype_translate_new(void);
void wowtype_translate_free(WowtypeTranslator *translator);
/* base_url 如 https://api.openai.com/v1；target 是语言代码（en、ja……）；
 * key_file 是放 API Key 的文件（一行），NULL/空串表示不带 Key。字符串都可为 NULL。 */
void wowtype_translate_configure(WowtypeTranslator *translator, const char *base_url,
                                 const char *model, const char *target, int formal,
                                 const char *key_file);
/* 用本地模型（ABI 1.1 起）：model 是 GGUF 文件；server 是 llama-server 的路径或名字（NULL/空串
 * 表示在 PATH 里找）；闲置 idle_secs 秒后停掉（0 表示不停）。model 为 NULL/空串时改回用上面配的
 * 接口，并马上停掉本地服务。llama-server 第一次翻译时才启动，只监听 127.0.0.1。 */
void wowtype_translate_configure_local(WowtypeTranslator *translator, const char *model,
                                       const char *server, unsigned int idle_secs);
/* 本地模型的 llama-server 正在跑时返回 1（ABI 1.1 起）。 */
int wowtype_translate_local_running(const WowtypeTranslator *translator);
/* 能翻译时返回 1：填了地址和模型，或者用本地模型且模型文件在。 */
int wowtype_translate_ready(const WowtypeTranslator *translator);
/* 开始翻译 text，取消别的请求；正在译或已经译好同一句话时什么也不做。 */
void wowtype_translate_start(WowtypeTranslator *translator, const char *text);
void wowtype_translate_cancel(WowtypeTranslator *translator);
/* 拍一份当前结果的快照，返回 WOWTYPE_TRANSLATE_*。下面取文字的函数读的都是这份快照，
 * 指针在下一次 poll 前有效。 */
int wowtype_translate_poll(WowtypeTranslator *translator);
/* 到目前的译文；状态是 RUNNING 时可能还没写完，没有就是空串。 */
const char *wowtype_translate_text(const WowtypeTranslator *translator);
/* 快照对应的原文。 */
const char *wowtype_translate_source(const WowtypeTranslator *translator);
const char *wowtype_translate_error(const WowtypeTranslator *translator);
/* 面板上的方向标签（「中→英」「英→中」），按 text 判断；下一次调用前有效。 */
const char *wowtype_translate_tag(WowtypeTranslator *translator, const char *text);

/* ---- 输入会话（ABI 1.3 起，1.4 加候选和分音节，1.5 加选词和学习，1.6 加选词键、翻页和展开面板，
 * 1.7 加 Ctrl+Delete 忘掉学错的词；
 * 见 docs/PORTING.md、docs/ABI.md）----
 *
 * 一个输入框一个会话：外壳把平台按键翻成 WowtypeKey 交给会话，按返回的 WowtypeFrame
 * 画编辑区、上屏。会话只能在一个线程里用。
 *
 * 暂定：输入行为还在一块一块从 fcitx5 外壳挪进来（docs/PORTING.md 第 2 步），挪完之前
 * 这组函数不在「只加不删」的承诺里。标了「过渡」的函数挪完就删；现在 handled = 0 的意思是
 * 「会话还不管这个键」，外壳接着用自己的逻辑处理（挪完以后就是「交给应用」）。
 *
 * 已经由会话处理的键：字母、隔音符（编辑区不空时）、退格（先撤销最后一次选词，没有选词
 * 才删字母）、Esc（清空）。候选列表（引擎候选 + 计算器、emoji 推荐、数字按键 emoji、日期时间）
 * 和编辑区分音节也由会话算（1.4 起），选词、上屏和学习也在会话里（1.5 起）；空格、回车、数字、
 * 分号引号选词、V 模式算式、双拼分号、翻页、移动候选、展开面板也由会话处理（1.6 起）。
 * 打字途中的 Ctrl+Delete、Ctrl+退格、Shift+Delete 忘掉光标处学过的词（1.7 起，frame->forgot）：
 * 带 Ctrl 的这几个键也要交给会话。
 * 还在外壳里的：打字途中的标点（先上屏再出标点）、工具栏、表情面板、互译。 */

typedef struct WowtypeSession WowtypeSession;

/* 修饰键位掩码（和 X11 / fcitx5 的 KeyState 取值一样）。 */
#define WOWTYPE_MOD_SHIFT (1u << 0)
#define WOWTYPE_MOD_CAPS (1u << 1)
#define WOWTYPE_MOD_CTRL (1u << 2)
#define WOWTYPE_MOD_ALT (1u << 3)
#define WOWTYPE_MOD_NUMLOCK (1u << 4) /* 1.6 起：和 CapsLock 一样不影响数字选词 */
#define WOWTYPE_MOD_SUPER (1u << 6)

/* 平台自己的翻页、移动候选热键（fcitx5 全局设置里的 [Hotkey/PrevPage] 等）或候选框上的
 * 翻页按钮：外壳翻成动作放进 WowtypeKey.action（1.6 起）。方向键带了动作也照横排竖排的规则走。
 * keysym 可以是 0（只有动作）。没在打字时动作交给应用。 */
#define WOWTYPE_KEY_ACTION_NONE 0
#define WOWTYPE_KEY_ACTION_PREV_PAGE 1
#define WOWTYPE_KEY_ACTION_NEXT_PAGE 2
#define WOWTYPE_KEY_ACTION_PREV_CANDIDATE 3
#define WOWTYPE_KEY_ACTION_NEXT_CANDIDATE 4
/* 1.10 起：外壳只是告诉会话有这个键（松开的、外壳自己处理掉的），会话不处理它，只用来判断
 * 单按 Shift（按住 Shift 时按了别的键就不算）。外壳每个非 Shift 的键都先这样报一下。 */
#define WOWTYPE_KEY_ACTION_OBSERVE 5
/* 1.10 起：设置里另设的切换键（ToggleKey），外壳认出来后带上这个动作交给会话：中 ↔ 英，
 * 在「译」里回中文；frame->mode_changed 为 1。开着工具栏、表情面板时别带（按键归面板）。 */
#define WOWTYPE_KEY_ACTION_TOGGLE_MODE 6
/* 1.10 起：进出「译」的快捷键（TranslateModeKey）：不在「译」里进「译」（打到一半的拼音带进去），
 * 在「译」里回到进来之前的模式（开着 translate_one_shot 时进的「译」只翻一句，1.17）。没有「译」（translate_mode 为 0）或者输入框带
 * WOWTYPE_KEY_HINT_NO_TRANSLATE 时 frame->handled 为 0，键交给应用。 */
#define WOWTYPE_KEY_ACTION_TOGGLE_TRANSLATE 7

/* 一次按键。keysym 是 XKB keysym 的子集（字母、数字、标点、方向、功能键）。
 * size 填 sizeof(WowtypeKey)：以后在末尾加字段，旧外壳没填的字段当 0。 */
typedef struct {
    uint32_t size;
    uint32_t keysym;
    uint32_t modifiers; /* WOWTYPE_MOD_* */
    uint32_t release;   /* 0 按下，1 松开 */
    uint32_t prev_char; /* 应用里光标前一个字符（Unicode 码位），读不到给 0。1.10 起会话按它决定
                         * 数字写法里的标点保持英文（读不到时看会话自己记的上一个字）、要不要自动补空格
                         * （读不到就不补），带 WOWTYPE_KEY_HINT_SURROUNDING 时还拿它核对会话记的上文 */
    uint32_t action;    /* WOWTYPE_KEY_ACTION_*（1.6 起） */
    uint32_t hints;     /* 1.10 起：WOWTYPE_KEY_HINT_*，输入框的情况 */
    uint32_t code;      /* 1.10 起：按键码（硬件键码），不知道给 0。单按 Shift 时按下、松开按它对上 */
    uint32_t repeat;    /* 1.10 起：按住不放的自动重复 */
    uint64_t time_ms;   /* 1.10 起：按键时刻（毫秒，单调递增的任意起点），不知道给 0 */
    uint32_t next_char; /* 1.12 起：应用里光标后一个字符，读不到给 0；带 WOWTYPE_KEY_HINT_NEXT_CHAR 时
                         * 0 是光标后确实没有字。自动配对跳过右标点、成对删之前拿它核对 */
} WowtypeKey;

/* WowtypeKey.hints（1.10 起）。 */
#define WOWTYPE_KEY_HINT_NO_AUTO_SPACE (1u << 0) /* 密码框、网址框、邮箱框：不自动补空格 */
#define WOWTYPE_KEY_HINT_PANEL_OPEN (1u << 1)    /* 外壳开着自己的面板（表情面板、工具栏）：按 Shift 不切中英文 */
#define WOWTYPE_KEY_HINT_NO_TRANSLATE (1u << 2)  /* 不能翻译的输入框（密码框）：「译」里也照常上屏 */
#define WOWTYPE_KEY_HINT_SURROUNDING (1u << 3)   /* 应用告诉了光标周围的文字：prev_char 为 0 是光标前确实没有字 */
#define WOWTYPE_KEY_HINT_NO_LEARN (1u << 4)      /* 确定是密码框：选的词也不学（回车上屏的原始字母串本来就不学）（1.11） */
#define WOWTYPE_KEY_HINT_NEXT_CHAR (1u << 5)     /* 应用告诉了光标后面的字：next_char 为 0 是光标后确实没有字；有选区时别带（1.12） */

/* 输入模式（1.10 起）。单按 Shift（Shift_L 0xffe1 / Shift_R 0xffe2 的按下、松开都交给会话）
 * 在中 → 英 →（WowtypeSessionConfig.translate_mode 时）译 → 中 之间切换，frame->mode_changed 为 1；
 * 设了 translate_key 时只在中 ↔ 英之间切（在「译」里回中文），「译」用 WOWTYPE_KEY_ACTION_TOGGLE_TRANSLATE 进出；
 * 开着 translate_one_shot（1.17）时也只在中 ↔ 英之间切，双击 Shift 进「译」只翻一句。
 * 英文模式下会话只管字母、数字前的自动空格，别的键都交给应用。互译时的上屏还在外壳。 */
#define WOWTYPE_MODE_CHINESE 0
#define WOWTYPE_MODE_ENGLISH 1
#define WOWTYPE_MODE_TRANSLATE 2

/* 用哪边的 Shift 单按切换（WowtypeSessionConfig.shift_toggle，1.10 起）。 */
#define WOWTYPE_SHIFT_TOGGLE_BOTH 0
#define WOWTYPE_SHIFT_TOGGLE_LEFT 1
#define WOWTYPE_SHIFT_TOGGLE_RIGHT 2
#define WOWTYPE_SHIFT_TOGGLE_OFF 3

/* 设置里能选的翻页键（WowtypeSessionConfig.page_keys 的位掩码）。PgUp PgDn 一直能用；
 * 方向键挑候选（WOWTYPE_ARROW_KEYS_CANDIDATES）时，横排上下键、竖排左右键也翻页。 */
#define WOWTYPE_PAGE_KEYS_MINUS (1u << 0)   /* - = */
#define WOWTYPE_PAGE_KEYS_BRACKET (1u << 1) /* [ ] */
#define WOWTYPE_PAGE_KEYS_COMMA (1u << 2)   /* , . */
#define WOWTYPE_PAGE_KEYS_TAB (1u << 3)     /* Shift+Tab Tab */

/* 分号、引号选词（WowtypeSessionConfig.select_keys）。 */
#define WOWTYPE_SELECT_KEYS_OFF 0
#define WOWTYPE_SELECT_KEYS_SEMICOLON 1       /* 分号选第 2 个 */
#define WOWTYPE_SELECT_KEYS_SEMICOLON_QUOTE 2 /* 再加引号选第 3 个 */

/* 打字途中方向键做什么（WowtypeSessionConfig.arrow_keys，1.10 起，#129）。 */
#define WOWTYPE_ARROW_KEYS_CANDIDATES 0 /* 挑候选，跟着 horizontal：横排左右选词、上翻页、下展开面板；
                                         * 竖排上下选词、左右翻页 */
#define WOWTYPE_ARROW_KEYS_CARET 1      /* 上下键选词；左右键在拼音里移动光标（字母插在光标处、退格删
                                         * 光标前一个，Home、End、Delete 也管光标），方向键不翻页 */

/* 会话的设置。size 填 sizeof(WowtypeSessionConfig)；外壳没填的字段（size 短）用默认值。
 * 传 NULL 全用默认。双拼开不开看引擎（wowtype_engine_set_shuangpin）。 */
typedef struct {
    uint32_t size;
    uint32_t page_size; /* 一页几个候选，0 用默认（9）；数字按键 emoji 只在第一页里找 */
    int calculator;     /* V 模式计算器，默认 1（双拼、五笔时是大写 V） */
    int date_time;      /* 日期时间候选，默认 1 */
    int emoji_suggest;  /* 打字推荐 emoji，默认 1 */
    int horizontal;     /* 1.6 起：候选横排，默认 1；0 竖排。方向键怎么用见 WOWTYPE_ARROW_KEYS_* */
    uint32_t page_keys; /* 1.6 起：WOWTYPE_PAGE_KEYS_*，默认 WOWTYPE_PAGE_KEYS_MINUS */
    int select_keys;    /* 1.6 起：WOWTYPE_SELECT_KEYS_*，默认 OFF */
    int pick_char;      /* 1.8 起：以词定字，打拼音途中 [ 上屏光标处候选的第一个字、] 最后一个字，
                         * 默认 1；page_keys 带 [ ] 时让给翻页 */
    int punct_style;    /* 1.10 起：0 全角（中文标点，默认）、1 半角（标点原样交给应用） */
    uint32_t auto_space; /* 1.10 起：中英文之间自动补空格，1 汉字和字母之间、2 汉字和数字之间，
                          * 可以相加；0 关（默认） */
    int shift_toggle;    /* 1.10 起：WOWTYPE_SHIFT_TOGGLE_*，默认两边都行 */
    uint32_t shift_tap_ms; /* 1.10 起：按住 Shift 多久以内松开算单按（毫秒），0 用默认 500 */
    int translate_mode;  /* 1.10 起：有「译」（配好了翻译服务）：单按 Shift 的循环里有它，
                          * WOWTYPE_KEY_ACTION_TOGGLE_TRANSLATE 进得去，默认 0 */
    int toolbar;         /* 1.10 起：只打一个 v 再按空格打开工具栏（双拼、五笔、互译时不开），默认 1 */
    int clipboard_history; /* 1.10 起：记剪贴板历史（工具栏「剪贴板」页的提示看它），默认 0 */
    int shuangpin_keys;  /* 1.10 起：双拼时编辑区显示打的键（uivs），不翻成全拼（shi'zhong），默认 0 */
    int arrow_keys;      /* 1.10 起：WOWTYPE_ARROW_KEYS_*，默认 CANDIDATES */
    int wubi;            /* 1.10 起：五笔 86，默认 0。字母是五笔码（最多四码，第五码顶字，空码丢掉），
                          * z 开头临时打全拼（候选带五笔码，不学习），计算器用大写 V，v + 空格不开工具栏，
                          * 五笔选的词不学习。引擎要先 wowtype_engine_load_wubi，没载入时照全拼打，
                          * frame->aux 提示没有码表。引擎的双拼开关要关着 */
    int wubi_auto_commit; /* 1.10 起：五笔打满四码、只有一个候选时直接上屏，默认 1 */
    int wubi_hint;       /* 1.10 起：五笔逐码提示的候选后面显示还要打的码（WowtypeCandidateInfo.comment），默认 1 */
    int translate_key;   /* 1.10 起：另设了进出「译」的快捷键（WOWTYPE_KEY_ACTION_TOGGLE_TRANSLATE），
                          * 单按 Shift 只在中 ↔ 英之间切，默认 0 */
    int association;     /* 1.11 起：上屏以后的联想（选词、整句上屏以后给出一页常跟在后面的词，
                          * frame->panel 是 WOWTYPE_PANEL_ASSOCIATION），默认 0：外壳要会画联想才开，
                          * 设置里 Association 的默认值是开。五笔、「译」、密码框（KEY_HINT_NO_TRANSLATE）不出 */
    int auto_pair_punct; /* 1.12 起：中文标点自动配对：全角标点下打 ( [ < { " ' 上屏成对的（）【】《》「」“”‘’，
                          * frame->cursor_delta 让外壳把光标挪到中间；在里面打完再按右半边跳过补好的那个
                          * （cursor_delta 为 +1），空的一对按退格两个一起删（frame->delete_next）。
                          * 默认 0：外壳要会挪光标、删字才开，设置里 AutoPairPunct 的默认值也是关 */
    int shift_double_tap; /* 1.14 起：双击 Shift 不切换（JetBrains 的双击 Shift 是「到处搜索」，#253）：单按以后
                           * 先不切，frame->wake_after_ms 叫外壳过一会儿调 wowtype_session_tick；0.35 秒以内又单按
                           * 一下就两下都不算（模式不变，没有 mode_changed）。没等到第二下时，按别的键（OBSERVE
                           * 也算，这个键照切了以后的模式处理）、到了时间（tick）、第二下没算成单按时切，这几个
                           * frame 都可能带 mode_changed（和 commit：打到一半切英文）。按键没带 time_ms 时照旧立刻切。
                           * 默认 0：外壳要会这些才开 */
    int translate_one_shot; /* 1.17 起：互译只翻一句（#191，translate_mode 时才起作用），默认 0：
                             * 单按 Shift 只在中 ↔ 英之间切；双击 Shift（要开着 shift_double_tap，0.35 秒以内单按
                             * 两下，不再两下都不算）、互译键（WOWTYPE_KEY_ACTION_TOGGLE_TRANSLATE）、_set_mode 进的
                             * 「译」都只翻一句：译文上屏（按过回车、译好了才上屏的在 tick 的 frame 里）、Esc、
                             * Shift+回车、单按 Shift、在「译」里再双击 / 按互译键都回到进来前的模式（中或英），
                             * 这些 frame 带 mode_changed，外壳要跟上。打到一半双击：拼音带进「译」接着打 */
    int numeric_punct_halfwidth; /* 1.23 起：符号自动转换（数字间部分中文标点自动替换为英文半角，如 12：00 → 12:00），默认 1 */
} WowtypeSessionConfig;

/* 一次调用之后外壳要做的事。归会话所有，和里面的字符串一起在同一个会话的下一次调用前有效。
 * 读 size 之外的字段前先看 size（旧核心给的结构体短）。 */
typedef struct {
    uint32_t size;
    int handled;           /* 会话处理了这个键；0 见上面「暂定」 */
    const char *commit;    /* 要上屏的字，没有为 NULL */
    const char *preedit;   /* 编辑区文字（不为 NULL）：已选的词 + 还没选的输入（分好音节，
                            * nihao 显示成 ni'hao，双拼显示成全拼；没有引擎时是原始输入） */
    int preedit_cursor;    /* 编辑区光标，UTF-8 字节偏移 */
    const char *aux;       /* 候选框上方的提示（1.10 起：工具栏、表情面板；打字时五笔的「空码」、
                            * 选了五笔却没有码表），没有为 NULL。可以没有候选只有提示 */
    int panel;             /* WOWTYPE_PANEL_*：0 普通一页、1 展开面板（横排按下键，6 列，一屏 6 行）、
                            * 2 表情面板（1.10 起，同样的网格，preedit 是搜索词）、
                            * 3 工具栏（1.10 起，竖排一列，一页 9 个）；面板的提示在 aux；
                            * 4 联想（1.11 起，没在打字，preedit 是空的；照普通候选框画，提示在 aux，
                            * 按 Tab 进了联想行时 cand_cursor 是光标，没进是 -1，这时别画序号：数字不选联想） */
    size_t cand_count;     /* 候选框里显示几个（一页，或展开面板的一屏）；用 wowtype_session_candidate 取 */
    int cand_cursor;       /* 光标在显示的这些里的位置；-1 不在这一页上（翻页按钮翻走以后） */
    int has_prev, has_next; /* 前面 / 后面还有一页（展开面板是一屏） */
    uint32_t wake_after_ms; /* >0：这么久后调 wowtype_session_tick（互译等译文；1.14 起单按 Shift 等双击） */
    int forgot;             /* 1.7 起：这次按键（Ctrl+Delete）让引擎忘掉了一个学过的词，
                             * 外壳该马上存用户词库和输入习惯（和上屏后存的一样） */
    int learned;            /* 1.10 起：这次上屏里有引擎学到的选词（选了引擎的候选、原样上屏输入），
                             * 外壳攒够次数存一次用户词库；只上屏了标点、emoji、计算结果、日期时间是 0 */
    int mode;               /* 1.10 起：这次调用以后的输入模式，WOWTYPE_MODE_* */
    int mode_changed;       /* 1.10 起：这次调用切换了输入模式（单按 Shift、wowtype_session_set_mode；
                             * 1.14 起开着 shift_double_tap 时也可能在 tick、OBSERVE 的 frame 里；
                             * 1.17 起开着 translate_one_shot 时「译」里上屏译文、Esc 的 frame，
                             * 和按过回车、译好了上屏的 tick 的 frame 里也可能有） */
    int translating;        /* 1.10 起：互译中（「译」、有翻译器、输入框能翻译）。上屏的字攒成原文，
                             * 不进 commit；下面四段字只在互译时有内容，否则是空串（不为 NULL） */
    const char *translate_source; /* 攒着的原文（编辑区里画在拼音前面） */
    const char *translate_text;   /* 显示的译文（原文改了、新译文还没写到上一句那么长时先留着上一句） */
    const char *translate_title;  /* 候选框上方：方向标签 +「互译：」 */
    const char *translate_status; /* 候选框下方的一行：出错原因、「翻译中…」、怎么上屏，没有是空串 */
    int translate_done;     /* translate_text 是译完的最终结果 */
    int cursor_delta;       /* 1.12 起：commit 落到应用以后把应用里的光标挪几格：负数左移、正数右移，0 不动
                             * （自动配对：上屏「（）」后 -1，跳过补好的右标点 +1，这时 commit 可能是先上屏的候选）。
                             * 外壳要保证先后：挪光标在这次的 commit 之后、下一个键之前 */
    int delete_next;        /* 1.12 起：1 时这次的退格没接（handled 为 0），成对删：外壳除了删光标前的字（退格），
                             * 还要删光标后的右标点（Delete），和挪光标的键走同一条路按顺序发 */
    size_t choice_index;    /* 1.12 起：这次上屏的候选在列表里的位置（1 起）；不是选候选为 0 */
    size_t cand_start;      /* 1.18 起：显示的第一个候选在全部候选里的序号（显示的第 i 个是 cand_start + i，
                             * 传给 wowtype_session_can_forget / _forget、_choose 用） */
    int delete_before;      /* 1.23 起：提交 commit 之前先删光标前的字符数（数字间符号自动转换用） */
} WowtypeFrame;

/* 建会话。engine 可以传 NULL（词库没载入好时也能打字，载入好了用 set_engine 补上）；
 * 传了的话要比会话活得久。config 可以传 NULL。 */
WowtypeSession *wowtype_session_new(WowtypeEngineHandle *engine, const WowtypeSessionConfig *config);
void wowtype_session_free(WowtypeSession *session);
/* 换引擎，可以传 NULL。 */
void wowtype_session_set_engine(WowtypeSession *session, WowtypeEngineHandle *engine);

/* 同步宿主输入框的光标前后文到会话。 */
void wowtype_session_set_context(WowtypeSession *session, const char *text);
void wowtype_session_set_right_context(WowtypeSession *session, const char *text);

/* 九宫格（T9）拼音模式开关、候选首音节列表（\n 分隔）与音节锁定（ABI 1.21）。 */
void wowtype_session_set_t9(WowtypeSession *session, int on);
const char *wowtype_session_t9_syllables(WowtypeSession *session);
const WowtypeFrame *wowtype_session_t9_pick_syllable(WowtypeSession *session, const char *syllable);
/* 改设置；config 为 NULL 全用默认。 */
void wowtype_session_configure(WowtypeSession *session, const WowtypeSessionConfig *config);
/* 现在的编辑区（不处理按键，handled 为 0）。session 为 NULL 时返回 NULL。 */
const WowtypeFrame *wowtype_session_frame(WowtypeSession *session);
/* 处理一次按键（按下和松开都给）。session 或 key 为 NULL 时返回 NULL。 */
const WowtypeFrame *wowtype_session_key(WowtypeSession *session, const WowtypeKey *key);
/* 清空编辑区；commit_pending 非 0 时，已选的词 + 原始输入放进 frame->commit（切换输入法、
 * 打字途中切英文时，和回车一样），原始字母串不记选词。commit_pending 为 0 是放弃（失去焦点、
 * 应用重置了输入框）：打到一半的丢掉，会话记的上文也作废（1.10 起），开着的工具栏、表情面板也收起来。 */
const WowtypeFrame *wowtype_session_reset(WowtypeSession *session, int commit_pending);
/* 切换输入模式（1.10 起，WOWTYPE_MODE_*）：外部命令、设置里的默认模式、外壳全局的模式用。
 * 切到英文时打到一半的（已选的词 + 原始输入）放进 frame->commit。 */
const WowtypeFrame *wowtype_session_set_mode(WowtypeSession *session, int mode);
/* 现在的输入模式（1.10 起），WOWTYPE_MODE_*；session 为 NULL 时是中文。 */
int wowtype_session_mode(const WowtypeSession *session);

/* 互译（1.10 起）。会话攒原文、0.5 秒没再打字（句末标点立刻）发请求、回车上屏译文（没译完先记下，
 * 译好了在 wowtype_session_tick 的 frame->commit 里）、Shift+回车上屏原文、Esc 清空、退格删原文；
 * 离开「译」时原文原样上屏。frame->wake_after_ms > 0 时外壳过这么久调一次 wowtype_session_tick。
 * 翻译器二选一：核心的（Linux）或外壳自己的函数表（macOS）。都要比会话活得久，释放前先设成 NULL。 */
void wowtype_session_set_translator(WowtypeSession *session, WowtypeTranslator *translator);
typedef struct {
    uint32_t size; /* sizeof(WowtypeTranslateBackend) */
    void *user;
    void (*start)(void *user, const char *text); /* 开始翻译 text，取消别的；同一句正在译或已译好时不动 */
    void (*cancel)(void *user);
    /* 写出原文、译文、出错原因（下一次 poll 前有效），返回 WOWTYPE_TRANSLATE_* */
    int (*poll)(void *user, const char **source, const char **text, const char **error);
    const char *(*tag)(void *user, const char *text); /* 方向标签（「中→英」），下一次 tag 前有效 */
} WowtypeTranslateBackend;
void wowtype_session_set_translate_backend(WowtypeSession *session,
                                           const WowtypeTranslateBackend *backend);
/* now_ms：单调时钟的毫秒数（和 WowtypeKey.time_ms 同一个时钟）。 */
const WowtypeFrame *wowtype_session_tick(WowtypeSession *session, uint64_t now_ms);
/* 外壳要上屏一段与拼音无关的字（工具栏、表情面板、语音识别结果）：互译时进原文，否则补好空格放进
 * frame->commit。prev_char 是应用里光标前的字，读不到给 0。 */
const WowtypeFrame *wowtype_session_commit_text(WowtypeSession *session, const char *text,
                                                uint32_t prev_char);
/* 工具栏和表情面板（1.10 起）。只打一个 v 再按空格会话自己打开工具栏；表情面板快捷键由外壳按设置认出来，
 * 调 toggle。开着时按键都归面板（带 Ctrl / Alt / Super 的组合键收起面板、交给应用），条目用候选的
 * 读法（wowtype_session_candidate、_candidate_info），选了的放进 frame->commit（互译时进原文）。
 * 剪贴板历史由外壳读系统剪贴板交给 wowtype_clipboard_remember（打开工具栏之前读一次）。 */
#define WOWTYPE_PANEL_NORMAL 0
#define WOWTYPE_PANEL_EXPANDED 1
#define WOWTYPE_PANEL_EMOJI 2
#define WOWTYPE_PANEL_TOOL 3
#define WOWTYPE_PANEL_ASSOCIATION 4 /* 1.11 起 */
#define WOWTYPE_TOOL_NONE 0
#define WOWTYPE_TOOL_MENU 1
#define WOWTYPE_TOOL_CLIPBOARD 2
#define WOWTYPE_TOOL_PHRASES 3
#define WOWTYPE_TOOL_SYMBOLS 4
#define WOWTYPE_TOOL_EMOJI 5
const WowtypeFrame *wowtype_session_toggle_emoji_panel(WowtypeSession *session);
/* 打开工具栏的一页或表情面板（WOWTYPE_TOOL_*）；WOWTYPE_TOOL_NONE 关上。 */
const WowtypeFrame *wowtype_session_open_tool(WowtypeSession *session, int tool);
/* 开着的面板，WOWTYPE_TOOL_*。 */
int wowtype_session_open_panel(const WowtypeSession *session);
/* 联想开着（frame->panel 是 WOWTYPE_PANEL_ASSOCIATION）返回 1，没有是 0。不改会话，之前拿到的 frame 照样有效：
 * 外壳没在打字时据此画联想行（候选用 _candidate_total / _candidate_info 或 _candidate 取，鼠标点了用
 * _choose / _select）。（1.11） */
int wowtype_session_association(const WowtypeSession *session);
/* 最近用过的 emoji 存在这个文件（一行一个，进程内所有会话共用，最多 18 个）；NULL 或空串只记在内存里并清空。 */
void wowtype_recent_emoji_path(const char *path);
/* 最近用过的 emoji，最近的在前；用 wowtype_candidates_* 读取并释放。 */
WowtypeCandidates *wowtype_recent_emoji_list(void);
/* 攒着的原文，没有是空串；在同一个会话下一次调用前有效。 */
const char *wowtype_session_translate_source(WowtypeSession *session);
/* 丢掉攒着的原文、取消这个会话的翻译请求（输入框失去焦点）。 */
const WowtypeFrame *wowtype_session_translate_clear(WowtypeSession *session);
/* 点候选（1.6 起）：index 是显示的这些（frame 的 cand_count 个）里的序号。和按数字键一样：
 * 句首词进已选栈，用完输入就上屏并记选词。序号不对时 handled 为 0。 */
const WowtypeFrame *wowtype_session_select(WowtypeSession *session, size_t index);
/* 显示的第 index 个候选的字（1.6 起），index < cand_count，不然返回 NULL。
 * 在同一会话下一次调用前有效。 */
const char *wowtype_session_candidate(WowtypeSession *session, size_t index);
/* 显示的第 index 个候选后面的小字（1.10 起：五笔还要打的码、z 临时拼音反查的五笔码），没有为空串；
 * 越界返回 NULL。和 WowtypeCandidateInfo.comment 一样，画在字后面、不上屏。 */
const char *wowtype_session_candidate_comment(WowtypeSession *session, size_t index);

/* 读会话的状态（外壳判断在不在打字、拼编辑区用）。返回的字符串在同一会话下一次调用前有效。 */
const char *wowtype_session_input(WowtypeSession *session);         /* 全部原始输入 */
const char *wowtype_session_remaining(WowtypeSession *session);     /* 还没选词的部分 */
const char *wowtype_session_selected_text(WowtypeSession *session); /* 已选的词连起来 */
/* 选第 index 个候选（全部候选里的序号，不分页）：emoji、计算结果、日期时间原样上屏不学习；
 * 句首词进已选栈、记一次选词；其余已选的词 + 它上屏，记选词（分几次选出来的整句也记一次）。
 * 序号不对时 handled 为 0。fcitx5 的候选框点了整个列表里的第几个时用；工具栏、表情面板开着时选面板的。
 * （1.10 删掉了 wowtype_session_append、_set_context：上文由会话自己记，面板的搜索词也在会话里。） */
const WowtypeFrame *wowtype_session_choose(WowtypeSession *session, size_t index);

/* 鼠标忘词（1.18 起，#229）：候选上点右键出「忘掉这个词」，和光标在它上面按 Ctrl+Delete 一样。
 * index 都是全部候选里的序号（和 _choose 一样不分页；显示的第 i 个是 frame->cand_start + i）。
 * can_forget：第 index 个是学过的词（用户词库里有、有选词热度或学到的搭配）返回 1；词库里本来就有、没学过的，
 * 设置里加的自定义词，emoji、计算结果、日期时间，五笔码的候选，开着工具栏 / 表情面板 / 联想，越界、NULL 返回 0。
 * 不改会话，之前拿到的 frame 和候选的字照样有效；外壳据此决定菜单里给不给这一项。
 * forget：忘掉第 index 个，候选原地重算，编辑区、页码和光标不动；真忘掉了 frame->forgot 为 1（外壳马上存
 * 用户词库和输入习惯），没东西可忘时什么也不做。没在打字、开着面板 / 联想、序号不对时 handled 为 0。 */
int wowtype_session_can_forget(WowtypeSession *session, size_t index);
const WowtypeFrame *wowtype_session_forget(WowtypeSession *session, size_t index);

/* 整个候选列表（不分页）：fcitx5 的候选框（CommonCandidateList）要整个列表，外壳抄过去画。
 * 工具栏、表情面板开着时是面板的条目。 */
#define WOWTYPE_CAND_WORD 0  /* 引擎的候选：选中要学习 */
#define WOWTYPE_CAND_PLAIN 1 /* 计算结果、日期时间、带换行的自定义词：原样上屏，不学习 */
#define WOWTYPE_CAND_EMOJI 2 /* emoji：上屏 commit，不学习 */
typedef struct {
    uint32_t size;      /* 填 sizeof(WowtypeCandidateInfo) */
    const char *text;   /* 候选框里显示的字 */
    const char *pinyin; /* 空格分音节；计算结果、emoji 这类为空串 */
    size_t consumed;    /* 用掉了还没选词那部分输入的多少字节；比它短是句首词 */
    int kind;           /* WOWTYPE_CAND_* */
    const char *commit; /* 选中时上屏的字（emoji 推荐在句尾对上时是「整句 + emoji」） */
    const char *emoji;  /* emoji 本身；不是 emoji 为空串 */
    const char *comment; /* 1.10 起：画在候选后面的小字，不上屏（五笔还要打的码、z 临时拼音反查的五笔码），
                          * 没有为空串 */
    size_t index;       /* 1.12 起：这个候选在列表里的位置（1 起）；0 表示不知道 */
} WowtypeCandidateInfo;
/* 候选个数。没有引擎、没在打字时为 0。 */
size_t wowtype_session_candidate_total(WowtypeSession *session);
/* 第 index 个候选写进 out（按 out->size 写）。返回 0 成功，-1 越界或参数为 NULL。
 * 字符串在同一会话下一次改了编辑区、上文、引擎或设置的调用前有效。 */
int wowtype_session_candidate_info(WowtypeSession *session, size_t index, WowtypeCandidateInfo *out);
/* （1.10 删掉了 wowtype_session_last_choice：学没学到词看 frame->learned，选了 emoji 由会话记进最近用过。） */

/* 候选框的页码、光标（1.6 起）：fcitx5 外壳的候选框（CommonCandidateList）要整个列表和页码、光标，
 * 用它和 candidate_info 抄。 */
typedef struct {
    uint32_t size;        /* 填 sizeof(WowtypeSessionView) */
    size_t page;          /* 普通候选框在第几页 */
    size_t cursor;        /* 普通候选框的光标（全部候选里的序号，可以不在这一页上） */
    int expanded;         /* 展开面板开着 */
    size_t grid_cursor;   /* 展开面板的光标（全部候选里的序号） */
    uint64_t generation;  /* 候选重算过几次：变了就重新抄候选 */
} WowtypeSessionView;
/* 返回 0 成功，-1 参数为 NULL。 */
int wowtype_session_view(WowtypeSession *session, WowtypeSessionView *out);

/* ---------------- 打字统计（1.12 起） ----------------
 *
 * 默认关：外壳读到 wowtype.conf 的 TypingStats=True 才调 wowtype_stats_set_enabled(stats, 1)。
 * 关着时什么都不做：不计数、不起线程、不读不建文件。
 *
 * 打开以后只记每天的聚合计数：上屏字符数（分汉字 / 字母 / 数字 / 标点 / 表情 / 其他）、活跃毫秒、
 * 每个物理键当天按下的次数、按输入模式和双拼方案分的字符数、候选位置 1–9 和第 10 个以后的次数。
 * 不记上屏的文字、词、拼音、按键顺序、每次按键或上屏的时刻；密码框（flags 带 WOWTYPE_STATS_SENSITIVE）整个不算。
 *
 * 按键和上屏只改内存，攒够（20 次上屏或 30 秒）交给记录器自己的写文件线程，按键的线程不碰文件。
 * 文件只有输入法写（0600，只留最近 400 天）；设置界面只读，清空调 wowtype_stats_clear
 * （或照 docs/CONFIG.md 的做法：旁边 stats.clear 里的整数加一、删掉 stats.json）。
 * 口径：两次上屏间隔超过 10 秒算休息，不计入活跃时长；长按只算一次。
 */
typedef struct WowtypeStats WowtypeStats;

#define WOWTYPE_STATS_SENSITIVE (1u << 0) /* 密码框 / 敏感输入框：这次按键或上屏不算 */

/* 建记录器（关着）。path 是统计文件的绝对路径；不读、不建文件。失败返回 NULL，原因用 wowtype_last_error 取。 */
WowtypeStats *wowtype_stats_new(const char *path);
/* 开着时把最后攒着的交出去，等写完再释放。NULL 什么都不做。 */
void wowtype_stats_free(WowtypeStats *stats);

/* 打开（非 0）或关上（0）。关上时丢掉内存里还没交出去的计数。返回 0 成功，-1 参数为 NULL。 */
int wowtype_stats_set_enabled(WowtypeStats *stats, int enabled);
/* 1 开，0 关（stats 为 NULL 也是 0）。 */
int wowtype_stats_enabled(const WowtypeStats *stats);

/* 一次物理按键。platform：0 = X11/fcitx5（code 是 XKB 键码，松开也要传，用来认长按），
 * 1 = macOS（NSEvent.keyCode，只传按下，自动重复外壳自己挡掉），
 * 2 = Windows（1.13 起；键盘消息 lParam 里的扫描码，带扩展键位的或上 0xE000，只传按下，自动重复外壳挡掉）。
 * down 非 0 表示按下。
 * 关着、密码框、热力图上没有的键不算。返回 0 成功，-1 参数为 NULL。 */
int wowtype_stats_key(WowtypeStats *stats, int platform, unsigned int code, int down,
                      unsigned int flags, int64_t now_ms);

/* 一次上屏。text 只用来数各类字符有几个，不留下。
 * source：quanpin / shuangpin / wubi / english / translate（别的不记）；scheme 是双拼方案名（只认字母数字，
 * 没有传 NULL 或空串）；cand_index：候选在列表里的位置（1 起），不是选候选上屏时传 0。
 * 返回 0 成功，-1 参数错误。 */
int wowtype_stats_commit(WowtypeStats *stats, const char *text, const char *source,
                         const char *scheme, int cand_index, unsigned int flags, int64_t now_ms);

/* 把攒着的交给写文件线程（不等写完；失焦时调）。返回 0。 */
int wowtype_stats_flush(WowtypeStats *stats, int64_t now_ms);
/* 等交出去的都写完。timeout_ms < 0 一直等。返回 0 写完了，-1 写失败或超时（原因见 wowtype_last_error）。 */
int wowtype_stats_wait(WowtypeStats *stats, int64_t timeout_ms);

/* 设置界面用：清空统计（输入法开着关着都行）。返回 0 成功，-1 失败。 */
int wowtype_stats_clear(const char *path);

/* 当前 Unix 毫秒。 */
int64_t wowtype_stats_now_ms(void);

/* ---- 开发者模式的打字记录（ABI 1.20 起） ----
 *
 * 调排序用的明文记录（docs/DEVLOG.md）：每次上屏记下打的原始输入、光标前的上文、当时的候选、选了第几个、
 * 怎么选的，放弃的和上屏后紧接着退格的也记。一行一个 JSON，追加进 path（0600，超过 16 MB 换一个，
 * 旧的留一份 path.1）。密码框（按键带 WOWTYPE_KEY_HINT_NO_LEARN）里不记。
 *
 * 默认关：外壳读到 wowtype.conf 的 DeveloperMode=True 才调 wowtype_devlog_configure(path, 1)，
 * 关掉时调 wowtype_devlog_configure(NULL, 0)。整个进程一份；打开以后会话的每次调用
 * （wowtype_session_key / _select / _choose / _reset ……）自己把记录写进文件，外壳不用再做别的。
 * 这是明文的打字记录：设置界面打开它时要说清楚，「导出日志」不要带上它。
 */

/* 打开（enabled 非 0）或关上。打开却没给路径返回 -1（照样是关着的），其余返回 0。 */
int wowtype_devlog_configure(const char *path, int enabled);
/* 开着没有（1 / 0）。 */
int wowtype_devlog_enabled(void);
/* 现在有焦点的应用（程序名、bundle id、exe 名），记在每条记录的 app 里；NULL 或空串是不知道。 */
void wowtype_devlog_set_app(const char *name);
/* 设置界面用：清空记录（删掉 path 和 path.1）。成功返回 0。 */
int wowtype_devlog_clear(const char *path);

/* ---- 跨设备剪贴板（ABI 1.19 起） ----
 *
 * 一台设备上复制的文字，在配过对的另一台设备上可以直接粘贴。内容用配对时换来的组密钥端到端加密，
 * 走局域网直连和 / 或用户自己部署的中转服务（relay/cloudflare）。配对由设置界面做（wowtype-sync 命令行），
 * 结果写在配对文件里；这里只管同步，盯着配对文件，变了自己跟上。
 *
 * 线程都是核心自己的，下面的函数都不阻塞。外壳要做的：
 *   1. 设置变了调 wowtype_sync_configure；
 *   2. 定时（一秒左右）把本机剪贴板现在的文字交给 wowtype_sync_observe（密码框里、标了「机密」的不交）；
 *      configure 以后第一次交的只当基准，不发——所以剪贴板是空的也要交（交空串），不然开机以后
 *      第一次复制的会被当成基准吞掉；
 *   3. 定时调 wowtype_sync_poll 取别的设备复制过来的，想让 Ctrl+V 也能贴就写进系统剪贴板
 *      （写进去以后 observe 报回来的同一段文字不会再往回发）；
 *   4. 有按键、切到输入法时调 wowtype_sync_touch（最近没人用就不一直挂着中转服务的连接）。
 * 核心不带 sync 特性编译时 wowtype_sync_new 返回 NULL，其余什么也不做。 */
typedef struct WowtypeSync WowtypeSync;

typedef struct WowtypeSyncConfig {
    uint32_t size;              /* sizeof(WowtypeSyncConfig)；以后只在末尾加字段 */
    int enabled;                /* 0 = 关（停掉所有线程） */
    int lan;                    /* 局域网直连 */
    const char *relay_url;      /* 中转服务的地址；NULL/空串不用 */
    const char *relay_key_file; /* 放中转服务访问口令的文件（一行）；NULL/空串没有 */
    const char *state_file;     /* 配对文件（设备编号、组密钥、配过对的设备） */
    const char *device_name;    /* 这台设备叫什么，显示在别的设备上 */
} WowtypeSyncConfig;

WowtypeSync *wowtype_sync_new(void);
void wowtype_sync_free(WowtypeSync *sync);
void wowtype_sync_configure(WowtypeSync *sync, const WowtypeSyncConfig *config);
/* 本机剪贴板现在是 text。返回 1 = 发给别的设备了，0 = 没发（没变、是别的设备刚传来的、空白、
 * 超过 16 KB、没打开或没配对）。 */
int wowtype_sync_observe(WowtypeSync *sync, const char *text);
void wowtype_sync_touch(WowtypeSync *sync);
/* 取一条别的设备复制过来的文字，同时记进剪贴板历史（v + 空格的「剪贴板」里看得到）；没有返回 NULL。
 * 返回的指针到下一次 wowtype_sync_poll 之前有效。 */
const char *wowtype_sync_poll(WowtypeSync *sync);
/* 上一次 wowtype_sync_poll 取到的那条是哪台设备复制的（设备自己起的名字，可能是空串）。 */
const char *wowtype_sync_from(const WowtypeSync *sync);
/* 现在的状态，一行 JSON：enabled、paired、devices、lan、lan_port、lan_peers、lan_error、
 * relay（off / no-token / connecting / ok / error）、relay_error、sent、received、error。
 * 返回的指针到下一次 wowtype_sync_status 之前有效。 */
const char *wowtype_sync_status(WowtypeSync *sync);

/* 配对（设置界面用，和 wowtype-sync 命令行是同一套）。结果写在配对文件里，输入法那边的 WowtypeSync
 * 盯着这个文件，自己跟上。主持、加入都在核心自己的线程里做，界面定时看 wowtype_sync_pairing_state。 */
typedef struct WowtypeSyncPairConfig {
    uint32_t size;              /* sizeof(WowtypeSyncPairConfig) */
    const char *state_file;     /* 配对文件 */
    const char *device_name;    /* 这台设备叫什么 */
    int lan;                    /* 在局域网里配 */
    const char *relay_url;      /* 经中转服务配；NULL/空串不用 */
    const char *relay_key_file;
} WowtypeSyncPairConfig;

typedef struct WowtypeSyncPairing WowtypeSyncPairing;

enum {
    WOWTYPE_SYNC_PAIR_STARTING = 0, /* 还在准备（主持）、正在找另一台（加入） */
    WOWTYPE_SYNC_PAIR_WAITING = 1,  /* 主持：配对码有了，等另一台输入；_text 是 6 位配对码 */
    WOWTYPE_SYNC_PAIR_DONE = 2,     /* 配好了；_text 是另一台的名字 */
    WOWTYPE_SYNC_PAIR_FAILED = 3,   /* 没配上；_text 是给用户看的原因 */
};

/* 主持：生成配对码，等另一台设备输入（5 分钟内有效）。 */
WowtypeSyncPairing *wowtype_sync_pair_host(const WowtypeSyncPairConfig *config);
/* 加入：拿另一台设备上显示的配对码去配。 */
WowtypeSyncPairing *wowtype_sync_pair_join(const WowtypeSyncPairConfig *config, const char *code);
int wowtype_sync_pairing_state(WowtypeSyncPairing *pairing);
/* 见上面各状态。返回的指针到下一次 wowtype_sync_pairing_text 之前有效。 */
const char *wowtype_sync_pairing_text(WowtypeSyncPairing *pairing);
/* 还在等的话取消（主持的不再认这个配对码），然后释放。 */
void wowtype_sync_pairing_free(WowtypeSyncPairing *pairing);
/* 这台设备取消配对（忘掉组密钥和别的设备；别的设备之间不受影响）。返回 0 成功，-1 失败。 */
int wowtype_sync_unpair(const char *state_file);
/* 配对文件里有什么，一行 JSON：{"paired":true,"devices":["名字",…]}（不含密钥）。
 * 返回的指针在这个线程下一次调 wowtype_sync_paired 之前有效。 */
const char *wowtype_sync_paired(const char *state_file);
/* 测试中转服务：地址对不对、口令对不对。要连网，会等到有结果（最多十几秒），放后台线程里调。
 * 返回 0 能用；-1 不能用，原因在 wowtype_last_error。 */
int wowtype_sync_ping(const char *relay_url, const char *relay_key_file);

/* 设置下一个按键的手机触屏空间邻键备选（如 "r:1450,w:4200"）；NULL/空串表示清空。返回 0 成功，-1 失败。 */
int wowtype_session_set_next_spatial(WowtypeSession *session, const char *spec);

#ifdef __cplusplus
}
#endif

#endif /* WOWTYPE_CORE_H */
