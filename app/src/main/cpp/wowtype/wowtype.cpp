/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#include "wowtype.h"

#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <unordered_set>

#include <fcitx-utils/log.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/statusarea.h>
#include <fcitx/userinterfacemanager.h>

namespace stdfs = std::filesystem;

namespace fcitx {

namespace {

uint64_t monotonicMs() {
    using namespace std::chrono;
    return static_cast<uint64_t>(
            duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count());
}

uint32_t mapFcitxStates(KeyStates states) {
    uint32_t m = 0;
    if (states.test(KeyState::Shift)) m |= (1u << 0);
    if (states.test(KeyState::CapsLock)) m |= (1u << 1);
    if (states.test(KeyState::Ctrl)) m |= (1u << 2);
    if (states.test(KeyState::Alt)) m |= (1u << 3);
    if (states.test(KeyState::NumLock)) m |= (1u << 4);
    if (states.test(KeyState::Super)) m |= (1u << 6);
    return m;
}

std::string trim(const std::string &s) {
    size_t b = 0;
    while (b < s.size() && (s[b] == ' ' || s[b] == '\t' || s[b] == '\r' || s[b] == '\n')) b++;
    size_t e = s.size();
    while (e > b && (s[e - 1] == ' ' || s[e - 1] == '\t' || s[e - 1] == '\r' || s[e - 1] == '\n')) e--;
    return s.substr(b, e - b);
}

std::string readDeviceIdFromInstallationYaml(const std::string &rimeDir) {
    std::ifstream in(rimeDir + "/installation.yaml");
    if (!in) return "echoime-android";
    std::string line;
    while (std::getline(in, line)) {
        auto pos = line.find("installation_id");
        if (pos == std::string::npos) continue;
        auto colon = line.find(':', pos);
        if (colon == std::string::npos) continue;
        std::string val = trim(line.substr(colon + 1));
        if (val.size() >= 2 && ((val.front() == '"' && val.back() == '"') ||
                                (val.front() == '\'' && val.back() == '\''))) {
            val = val.substr(1, val.size() - 2);
        }
        val = trim(val);
        if (!val.empty() && val.find('/') == std::string::npos && val.find("..") == std::string::npos) {
            return val;
        }
    }
    return "echoime-android";
}

size_t importRimeUserdbFile(WowtypeEngineHandle *eng, const stdfs::path &path) {
    std::ifstream in(path);
    if (!in) return 0;
    size_t added = 0;
    std::string line;
    while (std::getline(in, line)) {
        std::string t = trim(line);
        if (t.empty() || t[0] == '#') continue;
        auto p1 = t.find('\t');
        if (p1 == std::string::npos) continue;
        auto p2 = t.find('\t', p1 + 1);
        if (p2 == std::string::npos) continue;
        std::string py = trim(t.substr(0, p1));
        std::string word = trim(t.substr(p1 + 1, p2 - p1 - 1));
        std::string meta = t.substr(p2 + 1);
        if (py.empty() || word.empty()) continue;
        long commitCount = 0;
        std::istringstream iss(meta);
        std::string tok;
        while (iss >> tok) {
            if (tok.rfind("c=", 0) == 0) {
                commitCount = std::strtol(tok.c_str() + 2, nullptr, 10);
            }
        }
        if (commitCount <= 0) continue;
        if (wowtype_engine_add_user_word(eng, py.c_str(), word.c_str()) == 0) {
            added++;
        }
    }
    return added;
}

class WowTypeCandidateWord final : public CandidateWord {
public:
    WowTypeCandidateWord(WowTypeEngine *engine, size_t globalIdx,
                         const std::string &text, const std::string &comment)
            : CandidateWord(Text(text)), engine_(engine), globalIdx_(globalIdx) {
        if (!comment.empty()) {
            setComment(Text(comment));
        }
    }

    void select(InputContext *inputContext) const override {
        engine_->chooseCandidate(inputContext, globalIdx_);
    }

    size_t globalIndex() const { return globalIdx_; }

private:
    WowTypeEngine *engine_;
    size_t globalIdx_;
};

class WowTypeCandidateList final : public CandidateList,
                                   public BulkCandidateList,
                                   public PageableCandidateList,
                                   public ActionableCandidateList {
public:
    WowTypeCandidateList(WowTypeEngine *engine, InputContext *ic, WowtypeSession *session,
                         const WowtypeFrame *frame)
            : engine_(engine),
              ic_(ic),
              session_(session),
              total_(static_cast<int>(wowtype_session_candidate_total(session))),
              pageStart_(frame ? frame->cand_start : 0),
              pageCount_(frame ? frame->cand_count : 0),
              cursor_(frame ? frame->cand_cursor : -1),
              hasPrev_(frame && frame->has_prev != 0),
              hasNext_(frame && frame->has_next != 0) {
        setBulk(this);
        setPageable(this);
        setActionable(this);

        for (size_t i = 0; i < pageCount_; ++i) {
            size_t gidx = pageStart_ + i;
            labels_.emplace_back(std::to_string((i + 1) % 10) + " ");
            WowtypeCandidateInfo info{};
            info.size = sizeof(WowtypeCandidateInfo);
            std::string txt;
            std::string cmt;
            if (wowtype_session_candidate_info(session_, gidx, &info) == 0) {
                if (info.text) txt = info.text;
                if (info.comment) cmt = info.comment;
            }
            pageWords_.push_back(std::make_unique<WowTypeCandidateWord>(engine_, gidx, txt, cmt));
        }
    }

    const Text &label(int idx) const override { return labels_.at(static_cast<size_t>(idx)); }
    const CandidateWord &candidate(int idx) const override {
        return *pageWords_.at(static_cast<size_t>(idx));
    }
    int size() const override { return static_cast<int>(pageWords_.size()); }
    int cursorIndex() const override { return cursor_; }
    CandidateLayoutHint layoutHint() const override { return CandidateLayoutHint::Horizontal; }

    int totalSize() const override { return total_; }

    const CandidateWord &candidateFromAll(int idx) const override {
        if (idx < 0 || idx >= total_) {
            throw std::invalid_argument("Invalid global candidate index");
        }
        auto u = static_cast<size_t>(idx);
        if (u >= bulkWords_.size()) {
            bulkWords_.resize(u + 1);
        }
        if (!bulkWords_[u]) {
            WowtypeCandidateInfo info{};
            info.size = sizeof(WowtypeCandidateInfo);
            std::string txt;
            std::string cmt;
            if (wowtype_session_candidate_info(session_, u, &info) == 0) {
                if (info.text) txt = info.text;
                if (info.comment) cmt = info.comment;
            }
            bulkWords_[u] = std::make_unique<WowTypeCandidateWord>(engine_, u, txt, cmt);
        }
        return *bulkWords_[u];
    }

    bool hasPrev() const override { return hasPrev_; }
    bool hasNext() const override { return hasNext_; }
    void prev() override { engine_->changePage(ic_, true); }
    void next() override { engine_->changePage(ic_, false); }
    bool usedNextBefore() const override { return false; }

    bool hasAction(const CandidateWord &candidate) const override {
        const auto *w = dynamic_cast<const WowTypeCandidateWord *>(&candidate);
        if (!w || !session_) return false;
        return wowtype_session_can_forget(session_, w->globalIndex()) != 0;
    }

    std::vector<CandidateAction> candidateActions(const CandidateWord &candidate) const override {
        std::vector<CandidateAction> actions;
        if (hasAction(candidate)) {
            CandidateAction act;
            act.setId(0);
            act.setText("忘记该词");
            actions.push_back(std::move(act));
        }
        return actions;
    }

    void triggerAction(const CandidateWord &candidate, int id) override {
        if (id != 0) return;
        const auto *w = dynamic_cast<const WowTypeCandidateWord *>(&candidate);
        if (!w) return;
        engine_->forgetCandidate(ic_, w->globalIndex());
    }

private:
    WowTypeEngine *engine_;
    InputContext *ic_;
    WowtypeSession *session_;
    int total_;
    size_t pageStart_;
    size_t pageCount_;
    int cursor_;
    bool hasPrev_;
    bool hasNext_;
    std::vector<Text> labels_;
    std::vector<std::unique_ptr<WowTypeCandidateWord>> pageWords_;
    mutable std::vector<std::unique_ptr<WowTypeCandidateWord>> bulkWords_;
};

} // namespace

WowTypeState::WowTypeState(WowTypeEngine *engine) {
    WowtypeSessionConfig cfg = engine->sessionConfig();
    session_ = wowtype_session_new(nullptr, &cfg);
}

WowTypeState::~WowTypeState() {
    if (session_) {
        wowtype_session_free(session_);
        session_ = nullptr;
    }
}

WowTypeEngine::WowTypeEngine(Instance *instance)
        : instance_(instance),
          factory_([this](InputContext &) { return new WowTypeState(this); }) {
    const char *xdgData = std::getenv("XDG_DATA_HOME");
    std::string base = (xdgData && xdgData[0]) ? std::string(xdgData) : ".";
    dataDir_ = base + "/wowtype-data";
    userDir_ = base + "/wowtype";
    rimeDir_ = base + "/rime";

    instance_->inputContextManager().registerProperty("wowtypeState", &factory_);

    tradAction_.setShortText("简");
    tradAction_.setLongText("简/繁切换");
    tradAction_.setIcon("fcitx-chttrans-inactive");
    tradAction_.setChecked(false);
    tradAction_.connect<SimpleAction::Activated>([this](InputContext *ic) {
        bool nextTrad = !traditional_.load(std::memory_order_acquire);
        traditional_.store(nextTrad, std::memory_order_release);
        std::unique_lock<std::shared_mutex> lk(engineMu_);
        if (engine_) {
            wowtype_engine_set_traditional(engine_, nextTrad ? 1 : 0);
        }
        updateTradAction(ic);
    });
    instance_->userInterfaceManager().registerAction("wowtype-trad", &tradAction_);

    loaderThread_ = std::thread([this]() { loadEngineBackground(); });
    assocThread_ = std::thread([this]() { associateWorkerLoop(); });
}

WowTypeEngine::~WowTypeEngine() {
    {
        std::lock_guard<std::mutex> alk(assocMu_);
        assocStop_ = true;
        assocHasPending_ = false;
    }
    assocCv_.notify_all();
    if (assocThread_.joinable()) {
        assocThread_.join();
    }
    if (loaderThread_.joinable()) {
        loaderThread_.join();
    }
    // 先将所有活跃 InputContext 的会话解绑，确保 WowtypeEngineHandle 释放后无会话持有悬垂指针
    instance_->inputContextManager().foreach([this](InputContext *ic) {
        if (auto *state = ic->propertyFor(&factory_)) {
            if (state->session_) {
                wowtype_session_set_engine(state->session_, nullptr);
                state->engineAttached_ = false;
            }
        }
        return true;
    });

    std::unique_lock<std::shared_mutex> lk(engineMu_);
    if (engine_) {
        wowtype_engine_save_user_dict(engine_, (userDir_ + "/user.tsv").c_str());
        wowtype_engine_save_history(engine_, (userDir_ + "/history.tsv").c_str());
        wowtype_engine_save_wait(engine_, 2000);
        wowtype_engine_free(engine_);
        engine_ = nullptr;
    }
}

WowtypeSessionConfig WowTypeEngine::sessionConfig(bool sensitive, bool forceHalfwidth) const {
    WowtypeSessionConfig cfg{};
    cfg.size = sizeof(WowtypeSessionConfig);
    cfg.page_size = 9;
    cfg.calculator = 1;
    cfg.date_time = 1;
    cfg.emoji_suggest = 1;
    cfg.horizontal = 1;
    cfg.page_keys = WOWTYPE_PAGE_KEYS_MINUS;
    cfg.select_keys = WOWTYPE_SELECT_KEYS_OFF;
    cfg.pick_char = 1;
    cfg.punct_style = forceHalfwidth ? 1 : 0; // 密码框强制半角，正常会话全角中文标点
    cfg.auto_space = 0;
    cfg.shift_toggle = WOWTYPE_SHIFT_TOGGLE_OFF;
    cfg.shift_tap_ms = 500;
    cfg.translate_mode = 0;
    cfg.toolbar = 0;
    cfg.clipboard_history = 0;
    cfg.shuangpin_keys = 0;
    cfg.arrow_keys = WOWTYPE_ARROW_KEYS_CANDIDATES;
    cfg.wubi = 0;
    cfg.wubi_auto_commit = 1;
    cfg.wubi_hint = 1;
    cfg.translate_key = 0;
    cfg.association = 0;
    cfg.auto_pair_punct = sensitive ? 0 : (autoPairPunct_.load(std::memory_order_acquire) ? 1 : 0);
    cfg.shift_double_tap = 0;
    cfg.translate_one_shot = 0;
    cfg.numeric_punct_halfwidth =
            sensitive ? 0 : (autoConvertSymbol_.load(std::memory_order_acquire) ? 1 : 0);
    return cfg;
}

void WowTypeEngine::reloadPunctConfig() {
    bool autoConvertSymbol = true;
    bool autoPairPunct = true;
    std::ifstream in(userDir_ + "/config.ini");
    std::string line;
    while (std::getline(in, line)) {
        std::string t = trim(line);
        if (t.empty() || t[0] == '#') continue;
        auto eq = t.find('=');
        if (eq == std::string::npos) continue;
        std::string k = trim(t.substr(0, eq));
        std::string v = trim(t.substr(eq + 1));
        if (k == "auto_convert_symbol") {
            autoConvertSymbol = (v == "1" || v == "true");
        } else if (k == "auto_pair_punct") {
            autoPairPunct = (v == "1" || v == "true");
        }
    }
    autoConvertSymbol_.store(autoConvertSymbol, std::memory_order_release);
    autoPairPunct_.store(autoPairPunct, std::memory_order_release);
    reconfigureActiveSessions();
}

void WowTypeEngine::reconfigureActiveSessions() {
    instance_->inputContextManager().foreach([this](InputContext *ic) {
        if (auto *state = ic->propertyFor(&factory_)) {
            if (state->session_) {
                bool isPassword = ic->capabilityFlags().test(CapabilityFlag::Password);
                bool isSensitive = isPassword || ic->capabilityFlags().test(CapabilityFlag::Sensitive);
                auto cfg = sessionConfig(isSensitive, isPassword);
                wowtype_session_configure(state->session_, &cfg);
                state->sensitiveSuppressed_ = isSensitive;
                state->passwordHalfwidth_ = isPassword;
            }
        }
        return true;
    });
}

void WowTypeEngine::loadEngineBackground() {
    std::string lexPath = dataDir_ + "/lexicon.tsv";
    std::string lmPath = dataDir_ + "/words.lm";
    const char *lmArg = stdfs::is_regular_file(lmPath) ? lmPath.c_str() : nullptr;

    FCITX_INFO() << "WowType: loading lexicon from " << lexPath;
    WowtypeEngineHandle *eng = wowtype_engine_new(lexPath.c_str(), lmArg);
    if (!eng) {
        FCITX_ERROR() << "WowType: failed to load engine: " << wowtype_last_error();
        std::unique_lock<std::shared_mutex> lk(engineMu_);
        loadFinished_ = true;
        engineCv_.notify_all();
        return;
    }

    // 移动端轻量化调参：最多 120 候选 + 每键 NNLM 重排前 3 条 + 联想束深 2 步
    wowtype_engine_set_max_candidates(eng, 120);
    wowtype_engine_set_nnlm_rerank(eng, 3);
    wowtype_engine_set_associate_beam_depth(eng, 2);

    std::string enPath = dataDir_ + "/english.txt";
    if (stdfs::is_regular_file(enPath)) {
        wowtype_engine_load_english(eng, enPath.c_str());
    }
    std::string s2tPath = dataDir_ + "/s2t.tsv";
    if (stdfs::is_regular_file(s2tPath)) {
        wowtype_engine_load_conversion(eng, s2tPath.c_str());
    }
    std::string nnlmPath = dataDir_ + "/nnlm.bin";
    if (stdfs::is_regular_file(nnlmPath)) {
        wowtype_engine_load_nnlm(eng, nnlmPath.c_str());
    }

    std::error_code ec;
    stdfs::create_directories(userDir_, ec);
    std::string userTsv = userDir_ + "/user.tsv";
    if (stdfs::is_regular_file(userTsv)) {
        wowtype_engine_load_user_dict(eng, userTsv.c_str());
    }
    std::string histTsv = userDir_ + "/history.tsv";
    if (stdfs::is_regular_file(histTsv)) {
        wowtype_engine_load_history(eng, histTsv.c_str());
    }

    importRimeUserdbOnceLocked(eng);
    applyIniConfigLocked(eng);
    loadCustomPhrasesLocked(eng);
    loadExtraDictsLocked(eng);

    {
        std::unique_lock<std::shared_mutex> lk(engineMu_);
        engine_ = eng;
        loadFinished_ = true;
        engineCv_.notify_all();
    }
    FCITX_INFO() << "WowType: engine ready (v" << wowtype_version() << ")";
}

void WowTypeEngine::associateWorkerLoop() {
    while (true) {
        AssocRequest req;
        {
            std::unique_lock<std::mutex> alk(assocMu_);
            assocCv_.wait(alk, [this]() { return assocStop_ || assocHasPending_; });
            if (assocStop_) {
                return;
            }
            req = std::move(assocPending_);
            assocHasPending_ = false;
            assocRunningToken_ = req.token;
        }

        std::string joined;
        {
            std::shared_lock<std::shared_mutex> lk(engineMu_);
            if (engine_) {
                WowtypeCandidates *cands = wowtype_engine_associate(
                        engine_, req.left.c_str(), "", req.right.c_str(), req.limit);
                if (cands) {
                    size_t len = wowtype_candidates_len(cands);
                    for (size_t i = 0; i < len; ++i) {
                        const char *t = wowtype_candidates_text(cands, i);
                        if (t && t[0]) {
                            if (!joined.empty()) joined.push_back('\n');
                            joined.append(t);
                        }
                    }
                    wowtype_candidates_free(cands);
                }
            }
        }

        {
            std::lock_guard<std::mutex> alk(assocMu_);
            if (assocRunningToken_ == req.token) {
                assocRunningToken_.clear();
                assocReadyToken_ = req.token;
                assocReadyItems_ = std::move(joined);
            }
        }
    }
}

WowtypeEngineHandle *WowTypeEngine::waitEngineReady(int timeoutMs) {
    std::shared_lock<std::shared_mutex> lk(engineMu_);
    if (!loadFinished_ && timeoutMs > 0) {
        engineCv_.wait_for(lk, std::chrono::milliseconds(timeoutMs),
                           [this]() { return loadFinished_; });
    }
    return engine_;
}

void WowTypeEngine::applyIniConfigLocked(WowtypeEngineHandle *eng) {
    if (!eng) return;
    std::string schema = "rime_ice";
    unsigned int fuzzyMask = 0;
    bool typoCorrection = true;
    bool trad = traditional_.load(std::memory_order_acquire);
    bool autoConvertSymbol = true;
    bool autoPairPunct = true;

    std::ifstream in(userDir_ + "/config.ini");
    std::string line;
    while (std::getline(in, line)) {
        std::string t = trim(line);
        if (t.empty() || t[0] == '#') continue;
        auto eq = t.find('=');
        if (eq == std::string::npos) continue;
        std::string k = trim(t.substr(0, eq));
        std::string v = trim(t.substr(eq + 1));
        if (k == "schema") {
            schema = v;
        } else if (k == "fuzzy_mask") {
            fuzzyMask = static_cast<unsigned int>(std::strtoul(v.c_str(), nullptr, 10));
        } else if (k == "typo_correction") {
            typoCorrection = (v == "1" || v == "true");
        } else if (k == "traditional") {
            trad = (v == "1" || v == "true");
        } else if (k == "auto_convert_symbol") {
            autoConvertSymbol = (v == "1" || v == "true");
        } else if (k == "auto_pair_punct") {
            autoPairPunct = (v == "1" || v == "true");
        }
    }

    const char *spScheme = nullptr;
    if (schema == "double_pinyin_flypy") spScheme = "xiaohe";
    else if (schema == "double_pinyin") spScheme = "ziranma";
    else if (schema == "double_pinyin_mspy") spScheme = "microsoft";
    else if (schema == "double_pinyin_sogou") spScheme = "sogou";
    else if (schema == "double_pinyin_abc") spScheme = "abc";
    else if (schema == "double_pinyin_jiajia") spScheme = "pinyinjiajia";
    else if (schema == "double_pinyin_ziguang") spScheme = "ziguang";

    if (spScheme) {
        wowtype_engine_set_shuangpin(eng, 1);
        wowtype_engine_set_shuangpin_scheme(eng, spScheme);
    } else {
        wowtype_engine_set_shuangpin(eng, 0);
    }

    if (fuzzyMask != 0) {
        wowtype_engine_set_fuzzy(eng, 1);
        wowtype_engine_set_fuzzy_groups(eng, fuzzyMask);
    } else {
        wowtype_engine_set_fuzzy(eng, 0);
    }

    wowtype_engine_set_typo_correction(eng, typoCorrection ? 1 : 0);
    traditional_.store(trad, std::memory_order_release);
    wowtype_engine_set_traditional(eng, trad ? 1 : 0);
    autoConvertSymbol_.store(autoConvertSymbol, std::memory_order_release);
    autoPairPunct_.store(autoPairPunct, std::memory_order_release);
}

void WowTypeEngine::loadExtraDictsLocked(WowtypeEngineHandle *eng) {
    if (!eng) return;
    std::string extraTsv = userDir_ + "/extra_dicts.tsv";
    int n = wowtype_engine_load_extra_dict(eng, extraTsv.c_str());
    if (n >= 0) {
        FCITX_INFO() << "WowType: loaded " << n << " extra dict entries";
    }
}

void WowTypeEngine::loadCustomPhrasesLocked(WowtypeEngineHandle *eng) {
    if (!eng) return;
    std::string rimePhrase = rimeDir_ + "/custom_phrase.txt";
    std::string customTsv = userDir_ + "/custom.tsv";
    if (stdfs::is_regular_file(rimePhrase)) {
        std::ifstream in(rimePhrase);
        std::ostringstream out;
        out << "# Generated from custom_phrase.txt\n";
        std::string line;
        while (std::getline(in, line)) {
            std::string t = trim(line);
            if (t.empty() || t[0] == '#') continue;
            auto p1 = t.find('\t');
            if (p1 == std::string::npos) continue;
            auto p2 = t.find('\t', p1 + 1);
            std::string text = trim(t.substr(0, p1));
            std::string code = trim(p2 == std::string::npos ? t.substr(p1 + 1)
                                                            : t.substr(p1 + 1, p2 - p1 - 1));
            long weight = 100;
            if (p2 != std::string::npos) {
                weight = std::strtol(trim(t.substr(p2 + 1)).c_str(), nullptr, 10);
                if (weight <= 0) weight = 100;
            }
            if (!text.empty() && !code.empty()) {
                double freq = 1000000.0 + static_cast<double>(std::min(weight, 99999L)) * 100.0;
                out << code << '\t' << text << '\t' << static_cast<long long>(freq) << '\n';
            }
        }
        std::ofstream f(customTsv);
        f << out.str();
    }
    if (stdfs::is_regular_file(customTsv)) {
        wowtype_engine_load_custom_words(eng, customTsv.c_str());
    }
}

void WowTypeEngine::importRimeUserdbOnceLocked(WowtypeEngineHandle *eng) {
    if (!eng) return;
    stdfs::path marker = stdfs::path(userDir_) / ".rime_userdb_imported";
    if (stdfs::is_regular_file(marker)) return;

    size_t imported = 0;
    std::error_code ec;
    stdfs::path syncDir = stdfs::path(rimeDir_) / "sync";
    if (stdfs::is_directory(syncDir, ec)) {
        for (const auto &entry : stdfs::recursive_directory_iterator(syncDir, ec)) {
            if (!entry.is_regular_file()) continue;
            auto name = entry.path().filename().string();
            if (name.size() > 11 && name.compare(name.size() - 11, 11, ".userdb.txt") == 0) {
                imported += importRimeUserdbFile(eng, entry.path());
            }
        }
    }
    if (imported > 0) {
        wowtype_engine_save_user_dict(eng, (userDir_ + "/user.tsv").c_str());
    }
    std::ofstream out(marker);
    out << "imported=" << imported << "\n";
}

void WowTypeEngine::syncUserDataLocked(WowtypeEngineHandle *eng) {
    if (!eng) return;
    wowtype_engine_save_wait(eng, 2000);
    std::string userTsv = userDir_ + "/user.tsv";
    std::string histTsv = userDir_ + "/history.tsv";
    wowtype_engine_save_user_dict(eng, userTsv.c_str());
    wowtype_engine_save_history(eng, histTsv.c_str());
    learnedSinceSave_ = 0;
    lastSaveMs_ = monotonicMs();

    std::string deviceId = readDeviceIdFromInstallationYaml(rimeDir_);
    stdfs::path syncRoot = stdfs::path(rimeDir_) / "sync";
    stdfs::path selfDir = syncRoot / deviceId;
    std::error_code ec;
    stdfs::create_directories(selfDir, ec);

    if (stdfs::is_regular_file(userTsv) && stdfs::file_size(userTsv, ec) > 0) {
        stdfs::copy_file(userTsv, selfDir / "echoime_wowtype.user.tsv",
                      stdfs::copy_options::overwrite_existing, ec);
    }
    if (stdfs::is_regular_file(histTsv) && stdfs::file_size(histTsv, ec) > 0) {
        stdfs::copy_file(histTsv, selfDir / "echoime_wowtype.history.tsv",
                      stdfs::copy_options::overwrite_existing, ec);
    }

    bool mergedUser = false;
    bool mergedHist = false;
    if (stdfs::is_directory(syncRoot, ec)) {
        for (const auto &dir : stdfs::directory_iterator(syncRoot, ec)) {
            if (!dir.is_directory()) continue;
            std::string peer = dir.path().filename().string();
            if (peer == deviceId || peer.empty() || peer[0] == '.') continue;
            stdfs::path peerTsv = dir.path() / "echoime_wowtype.user.tsv";
            stdfs::path peerHist = dir.path() / "echoime_wowtype.history.tsv";
            if (stdfs::is_regular_file(peerTsv)) {
                if (wowtype_engine_load_user_dict(eng, peerTsv.c_str()) > 0) {
                    mergedUser = true;
                }
                if (stdfs::is_regular_file(peerHist) &&
                    wowtype_engine_load_history(eng, peerHist.c_str()) > 0) {
                    mergedHist = true;
                }
            } else {
                for (const auto &f : stdfs::directory_iterator(dir.path(), ec)) {
                    if (!f.is_regular_file()) continue;
                    auto fname = f.path().filename().string();
                    if (fname.size() > 11 && fname.compare(fname.size() - 11, 11, ".userdb.txt") == 0) {
                        if (importRimeUserdbFile(eng, f.path()) > 0) {
                            mergedUser = true;
                        }
                    }
                }
            }
        }
    }
    if (mergedUser) {
        wowtype_engine_save_user_dict(eng, userTsv.c_str());
    }
    if (mergedHist) {
        wowtype_engine_save_history(eng, histTsv.c_str());
    }
    loadCustomPhrasesLocked(eng);
}

void WowTypeEngine::updateTradAction(InputContext *ic) {
    bool trad = traditional_.load(std::memory_order_acquire);
    tradAction_.setShortText(trad ? "繁" : "简");
    tradAction_.setIcon(trad ? "fcitx-chttrans-active" : "fcitx-chttrans-inactive");
    tradAction_.setChecked(trad);
    if (ic) {
        tradAction_.update(ic);
        ic->updateUserInterface(UserInterfaceComponent::StatusArea);
    }
}

static void appendUtf8Capped(std::string &dst, const char *delta, size_t maxChars) {
    if (!delta || !delta[0]) return;
    dst.append(delta);
    if (!utf8::validate(dst)) {
        dst.clear();
        return;
    }
    size_t total = utf8::length(dst);
    if (total > maxChars) {
        auto cut = utf8::ncharByteLength(dst.begin(), total - maxChars);
        if (cut > 0 && static_cast<size_t>(cut) <= dst.size()) {
            dst.erase(0, static_cast<size_t>(cut));
        }
    }
}

static void truncateUtf8Prefix(std::string &s, size_t maxChars) {
    if (s.empty()) return;
    if (!utf8::validate(s)) {
        s.clear();
        return;
    }
    size_t total = utf8::length(s);
    if (total > maxChars) {
        auto cut = utf8::ncharByteLength(s.begin(), maxChars);
        if (cut >= 0 && static_cast<size_t>(cut) <= s.size()) {
            s.erase(static_cast<size_t>(cut));
        }
    }
}

static void popLastUtf8Char(std::string &s) {
    if (s.empty()) return;
    size_t i = s.size();
    while (i > 0) {
        --i;
        if ((static_cast<unsigned char>(s[i]) & 0xC0) != 0x80) {
            break;
        }
    }
    s.erase(i);
}

static uint32_t lastUtf8Codepoint(const std::string &s) {
    if (s.empty() || !utf8::validate(s)) return 0;
    uint32_t cp = 0;
    auto it = s.end();
    while (it != s.begin()) {
        --it;
        if ((static_cast<unsigned char>(*it) & 0xC0) != 0x80) break;
    }
    utf8::getNextChar(it, s.end(), &cp);
    return utf8::isValidChar(cp) ? cp : 0;
}

static uint32_t firstUtf8Codepoint(const std::string &s) {
    if (s.empty() || !utf8::validate(s)) return 0;
    uint32_t cp = 0;
    utf8::getNextChar(s.begin(), s.end(), &cp);
    return utf8::isValidChar(cp) ? cp : 0;
}

static std::string popFirstUtf8Char(std::string &s) {
    if (s.empty() || !utf8::validate(s)) return "";
    auto next = utf8::nextChar(s.begin());
    size_t len = static_cast<size_t>(std::distance(s.begin(), next));
    if (len == 0 || len > s.size()) return "";
    std::string head = s.substr(0, len);
    s.erase(0, len);
    return head;
}

void WowTypeEngine::maybePersistLearning(bool forgot, bool learned) {
    std::shared_lock<std::shared_mutex> lk(engineMu_);
    if (!engine_) return;
    uint64_t now = monotonicMs();
    if (forgot) {
        wowtype_engine_save_user_dict_async(engine_, (userDir_ + "/user.tsv").c_str());
        wowtype_engine_save_history_async(engine_, (userDir_ + "/history.tsv").c_str());
        learnedSinceSave_ = 0;
        lastSaveMs_ = now;
        return;
    }
    if (learned) {
        learnedSinceSave_++;
        if (learnedSinceSave_ >= 5 || (lastSaveMs_ > 0 && now >= lastSaveMs_ + 5000)) {
            wowtype_engine_save_user_dict_async(engine_, (userDir_ + "/user.tsv").c_str());
            wowtype_engine_save_history_async(engine_, (userDir_ + "/history.tsv").c_str());
            learnedSinceSave_ = 0;
            lastSaveMs_ = now;
        } else if (lastSaveMs_ == 0) {
            lastSaveMs_ = now;
        }
    }
}

static size_t utf16UnitsForCodepoints(const std::string &s, size_t cpCount) {
    size_t units = 0;
    size_t idx = 0;
    auto it = s.begin();
    while (it != s.end() && idx < cpCount) {
        uint32_t cp = 0;
        it = utf8::getNextChar(it, s.end(), &cp);
        units += (cp > 0xFFFF) ? 2 : 1;
        idx++;
    }
    return units;
}

void WowTypeEngine::applyFrame(InputContext *ic, WowTypeState *state, const WowtypeFrame *frame) {
    if (!ic || !state || !frame) return;
    if (frame->delete_before > 0) {
        int del = frame->delete_before;
        ic->deleteSurroundingText(-del, static_cast<unsigned int>(del));
        if (hasSyncedContext_) {
            for (int i = 0; i < del; ++i) {
                popLastUtf8Char(syncedLeftContext_);
            }
        }
    }
    if (frame->commit && frame->commit[0]) {
        std::string commitStr(frame->commit);
        if (frame->cursor_delta < 0 && utf8::validate(commitStr)) {
            size_t totalCp = utf8::length(commitStr);
            size_t back = static_cast<size_t>(-frame->cursor_delta);
            if (back <= totalCp) {
                size_t keepCp = totalCp - back;
                size_t cursorUnits = utf16UnitsForCodepoints(commitStr, keepCp);
                ic->commitStringWithCursor(commitStr, cursorUnits);
                if (hasSyncedContext_) {
                    auto byteCut = utf8::ncharByteLength(commitStr.begin(), keepCp);
                    std::string leftPart = commitStr.substr(0, static_cast<size_t>(byteCut));
                    std::string rightPart = commitStr.substr(static_cast<size_t>(byteCut));
                    appendUtf8Capped(syncedLeftContext_, leftPart.c_str(), 160);
                    syncedRightContext_ = rightPart + syncedRightContext_;
                    truncateUtf8Prefix(syncedRightContext_, 48);
                }
            } else {
                ic->commitString(commitStr);
                if (hasSyncedContext_) {
                    appendUtf8Capped(syncedLeftContext_, commitStr.c_str(), 160);
                }
            }
        } else {
            ic->commitString(commitStr);
            // 紧跟本地上屏即时推进已同步左文，避免异步 IO 尚未回写前被旧左文覆写
            if (hasSyncedContext_) {
                appendUtf8Capped(syncedLeftContext_, commitStr.c_str(), 160);
            }
            if (frame->cursor_delta > 0) {
                for (int i = 0; i < frame->cursor_delta; ++i) {
                    ic->forwardKey(Key(FcitxKey_Right, KeyState::Virtual));
                    if (hasSyncedContext_) {
                        std::string moved = popFirstUtf8Char(syncedRightContext_);
                        if (!moved.empty()) {
                            appendUtf8Capped(syncedLeftContext_, moved.c_str(), 160);
                        }
                    }
                }
            }
        }
    } else if (frame->cursor_delta != 0) {
        KeySym arrow = frame->cursor_delta > 0 ? FcitxKey_Right : FcitxKey_Left;
        int steps = frame->cursor_delta > 0 ? frame->cursor_delta : -frame->cursor_delta;
        for (int i = 0; i < steps; ++i) {
            ic->forwardKey(Key(arrow, KeyState::Virtual));
            if (hasSyncedContext_) {
                if (frame->cursor_delta > 0) {
                    std::string moved = popFirstUtf8Char(syncedRightContext_);
                    if (!moved.empty()) {
                        appendUtf8Capped(syncedLeftContext_, moved.c_str(), 160);
                    }
                } else {
                    hasSyncedContext_ = false;
                    syncedLeftContext_.clear();
                    syncedRightContext_.clear();
                }
            }
        }
    }
    if (frame->delete_next != 0) {
        ic->deleteSurroundingText(0, 1);
        if (hasSyncedContext_) {
            popFirstUtf8Char(syncedRightContext_);
        }
    }
    auto &panel = ic->inputPanel();
    panel.reset();

    std::string preeditStr = frame->preedit ? frame->preedit : "";
    if (!preeditStr.empty()) {
        Text preedit;
        preedit.append(preeditStr, TextFormatFlag::Underline);
        preedit.setCursor(frame->preedit_cursor);
        if (ic->capabilityFlags().test(CapabilityFlag::Preedit)) {
            panel.setClientPreedit(preedit);
        } else {
            panel.setPreedit(preedit);
        }
    }

    size_t total = wowtype_session_candidate_total(state->session_);
    if (total > 0) {
        panel.setCandidateList(
                std::make_unique<WowTypeCandidateList>(this, ic, state->session_, frame));
    }

    ic->updatePreedit();
    ic->updateUserInterface(UserInterfaceComponent::InputPanel);
    maybePersistLearning(frame->forgot != 0, frame->learned != 0);
}

void WowTypeEngine::activate(const InputMethodEntry &entry, InputContextEvent &event) {
    FCITX_UNUSED(entry);
    pendingSpatialAlts_.clear();
    auto *ic = event.inputContext();
    ic->statusArea().addAction(StatusGroup::InputMethod, &tradAction_);
    updateTradAction(ic);
}

void WowTypeEngine::deactivate(const InputMethodEntry &entry, InputContextEvent &event) {
    FCITX_UNUSED(entry);
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    if (state && state->session_) {
        const WowtypeFrame *frame = wowtype_session_reset(state->session_, 1);
        applyFrame(ic, state, frame);
    }
    ic->statusArea().clearGroup(StatusGroup::InputMethod);
    syncedLeftContext_.clear();
    syncedRightContext_.clear();
    hasSyncedContext_ = false;
    pendingSpatialAlts_.clear();
}

void WowTypeEngine::reset(const InputMethodEntry &entry, InputContextEvent &event) {
    FCITX_UNUSED(entry);
    pendingSpatialAlts_.clear();
    syncedLeftContext_.clear();
    syncedRightContext_.clear();
    hasSyncedContext_ = false;
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    if (state && state->session_) {
        const WowtypeFrame *frame = wowtype_session_reset(state->session_, 0);
        applyFrame(ic, state, frame);
    }
}

void WowTypeEngine::save() {
    std::shared_lock<std::shared_mutex> lk(engineMu_);
    if (!engine_) return;
    wowtype_engine_save_user_dict_async(engine_, (userDir_ + "/user.tsv").c_str());
    wowtype_engine_save_history_async(engine_, (userDir_ + "/history.tsv").c_str());
    learnedSinceSave_ = 0;
    lastSaveMs_ = monotonicMs();
}

static std::string urlDecodeParam(const std::string &s) {
    std::string out;
    out.reserve(s.size());
    auto hexVal = [](char c) -> int {
        if (c >= '0' && c <= '9') return c - '0';
        if (c >= 'a' && c <= 'f') return c - 'a' + 10;
        if (c >= 'A' && c <= 'F') return c - 'A' + 10;
        return -1;
    };
    for (size_t i = 0; i < s.size(); ++i) {
        if (s[i] == '+') {
            out.push_back(' ');
        } else if (s[i] == '%' && i + 2 < s.size()) {
            int hi = hexVal(s[i + 1]);
            int lo = hexVal(s[i + 2]);
            if (hi >= 0 && lo >= 0) {
                out.push_back(static_cast<char>((hi << 4) | lo));
                i += 2;
            } else {
                out.push_back(s[i]);
            }
        } else {
            out.push_back(s[i]);
        }
    }
    return out;
}

void WowTypeEngine::setSubConfig(const std::string &path, const RawConfig &config) {
    if (path == "context") {
        const auto *leftVal = config.valueByPath("Left");
        const auto *rightVal = config.valueByPath("Right");
        syncedLeftContext_ = leftVal ? *leftVal : "";
        syncedRightContext_ = rightVal ? *rightVal : "";
        truncateUtf8Prefix(syncedRightContext_, 48);
        hasSyncedContext_ = true;
        return;
    }
    if (path == "spatial") {
        const auto *altsVal = config.valueByPath("Alts");
        pendingSpatialAlts_ = altsVal ? *altsVal : "";
        return;
    }
    if (path == "associate_start") {
        const auto *tokVal = config.valueByPath("Token");
        const auto *leftVal = config.valueByPath("Left");
        const auto *rightVal = config.valueByPath("Right");
        const auto *limVal = config.valueByPath("Limit");
        size_t limit = 16;
        if (limVal && !limVal->empty()) {
            long n = std::strtol(limVal->c_str(), nullptr, 10);
            if (n >= 1 && n <= 32) limit = static_cast<size_t>(n);
        }
        {
            std::lock_guard<std::mutex> alk(assocMu_);
            assocPending_.token = tokVal ? *tokVal : "";
            assocPending_.left = leftVal ? *leftVal : "";
            assocPending_.right = rightVal ? *rightVal : "";
            assocPending_.limit = limit;
            assocHasPending_ = !assocPending_.token.empty();
            if (assocHasPending_) {
                assocRunningToken_.clear();
                assocReadyToken_.clear();
                assocReadyItems_.clear();
            }
        }
        assocCv_.notify_one();
        return;
    }
    if (path == "t9_mode") {
        const auto *enVal = config.valueByPath("Enabled");
        bool on = enVal && (*enVal == "1" || *enVal == "true");
        bool prev = t9Mode_.exchange(on, std::memory_order_acq_rel);
        if (auto *ic = instance_->mostRecentInputContext()) {
            auto *state = ic->propertyFor(&factory_);
            if (state && state->session_) {
                wowtype_session_set_t9(state->session_, on ? 1 : 0);
                if (prev != on) {
                    const WowtypeFrame *frame = wowtype_session_reset(state->session_, 0);
                    applyFrame(ic, state, frame);
                }
            }
        }
        return;
    }
    if (path == "t9_pick_syllable") {
        const auto *sylVal = config.valueByPath("Syllable");
        if (sylVal && !sylVal->empty()) {
            if (auto *ic = instance_->mostRecentInputContext()) {
                auto *state = ic->propertyFor(&factory_);
                if (state && state->session_) {
                    const WowtypeFrame *frame =
                            wowtype_session_t9_pick_syllable(state->session_, sylVal->c_str());
                    applyFrame(ic, state, frame);
                }
            }
        }
        return;
    }
    if (path == "reload_punct") {
        reloadPunctConfig();
        return;
    }
    if (path == "learn") {
        WowtypeEngineHandle *eng = waitEngineReady(5000);
        if (!eng) return;
        const auto *leftVal = config.valueByPath("Left");
        const auto *wordVal = config.valueByPath("Word");
        bool didLearn = false;
        {
            std::shared_lock<std::shared_mutex> lk(engineMu_);
            if (engine_ && wordVal && !wordVal->empty()) {
                if (leftVal) {
                    wowtype_engine_set_context(engine_, leftVal->c_str());
                }
                wowtype_engine_record_selection(engine_, wordVal->c_str());
                didLearn = true;
            }
        }
        if (didLearn) {
            maybePersistLearning(false, true);
        }
        return;
    }
    WowtypeEngineHandle *eng = waitEngineReady(5000);
    if (!eng) return;
    std::unique_lock<std::shared_mutex> lk(engineMu_);
    if (path == "sync") {
        syncUserDataLocked(eng);
    } else if (path == "reload" || path == "deploy") {
        applyIniConfigLocked(eng);
        loadCustomPhrasesLocked(eng);
        loadExtraDictsLocked(eng);
        lk.unlock();
        reconfigureActiveSessions();
        return;
    }
}

const Configuration *WowTypeEngine::getSubConfig(const std::string &path) const {
    if (path == "t9_syllables") {
        std::string items;
        if (auto *ic = instance_->mostRecentInputContext()) {
            auto *state = ic->propertyFor(&factory_);
            if (state && state->session_) {
                const char *s = wowtype_session_t9_syllables(state->session_);
                if (s && s[0]) {
                    items = s;
                }
            }
        }
        lastT9SyllablesResult_.items.setValue(items);
        return &lastT9SyllablesResult_;
    }
    if (path.rfind("associate_poll?", 0) == 0) {
        std::string token;
        std::string query = path.substr(15);
        size_t eq = query.find("token=");
        if (eq != std::string::npos) {
            size_t end = query.find('&', eq + 6);
            std::string rawTok = (end == std::string::npos)
                    ? query.substr(eq + 6)
                    : query.substr(eq + 6, end - eq - 6);
            token = urlDecodeParam(rawTok);
        }
        std::string status = "STALE";
        {
            std::lock_guard<std::mutex> alk(assocMu_);
            if (!token.empty() && assocReadyToken_ == token) {
                status = "READY\n" + assocReadyItems_;
            } else if (!token.empty() &&
                       ((assocHasPending_ && assocPending_.token == token) ||
                        assocRunningToken_ == token)) {
                status = "PENDING";
            }
        }
        lastAssociateResult_.items.setValue(status);
        return &lastAssociateResult_;
    }
    if (path.rfind("associate?", 0) != 0) {
        return nullptr;
    }
    std::string left;
    std::string right;
    size_t limit = 8;
    std::string query = path.substr(10);
    size_t start = 0;
    while (start <= query.size()) {
        size_t amp = query.find('&', start);
        std::string part = (amp == std::string::npos) ? query.substr(start)
                                                      : query.substr(start, amp - start);
        size_t eq = part.find('=');
        if (eq != std::string::npos) {
            std::string k = part.substr(0, eq);
            std::string v = urlDecodeParam(part.substr(eq + 1));
            if (k == "left") {
                left = std::move(v);
            } else if (k == "right") {
                right = std::move(v);
            } else if (k == "limit") {
                long n = std::strtol(v.c_str(), nullptr, 10);
                if (n >= 1 && n <= 32) limit = static_cast<size_t>(n);
            }
        }
        if (amp == std::string::npos) break;
        start = amp + 1;
    }

    std::string joined;
    {
        std::shared_lock<std::shared_mutex> lk(engineMu_);
        if (engine_) {
            WowtypeCandidates *cands =
                    wowtype_engine_associate(engine_, left.c_str(), "", right.c_str(), limit);
            if (cands) {
                size_t len = wowtype_candidates_len(cands);
                for (size_t i = 0; i < len; ++i) {
                    const char *t = wowtype_candidates_text(cands, i);
                    if (t && t[0]) {
                        if (!joined.empty()) joined.push_back('\n');
                        joined.append(t);
                    }
                }
                wowtype_candidates_free(cands);
            }
        }
    }
    lastAssociateResult_.items.setValue(joined);
    return &lastAssociateResult_;
}

void WowTypeEngine::keyEvent(const InputMethodEntry &entry, KeyEvent &event) {
    FCITX_UNUSED(entry);
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->session_) return;

    bool isPassword = ic->capabilityFlags().test(CapabilityFlag::Password);
    bool isSensitive = isPassword || ic->capabilityFlags().test(CapabilityFlag::Sensitive);

    if (!state->engineAttached_) {
        WowtypeEngineHandle *eng = waitEngineReady(3000);
        if (eng) {
            wowtype_session_set_engine(state->session_, eng);
            auto cfg = sessionConfig(isSensitive, isPassword);
            wowtype_session_configure(state->session_, &cfg);
            state->sensitiveSuppressed_ = isSensitive;
            state->passwordHalfwidth_ = isPassword;
            state->engineAttached_ = true;
        }
    }
    if (state->sensitiveSuppressed_ != isSensitive || state->passwordHalfwidth_ != isPassword) {
        auto cfg = sessionConfig(isSensitive, isPassword);
        wowtype_session_configure(state->session_, &cfg);
        state->sensitiveSuppressed_ = isSensitive;
        state->passwordHalfwidth_ = isPassword;
    }
    wowtype_session_set_t9(state->session_, t9Mode_.load(std::memory_order_acquire) ? 1 : 0);

    WowtypeKey k{};
    k.size = sizeof(WowtypeKey);
    k.keysym = static_cast<uint32_t>(event.key().sym());
    k.modifiers = mapFcitxStates(event.key().states());
    k.release = event.isRelease() ? 1u : 0u;
    k.time_ms = monotonicMs();
    if (isSensitive) {
        k.hints |= WOWTYPE_KEY_HINT_NO_LEARN | WOWTYPE_KEY_HINT_NO_AUTO_SPACE;
        syncedLeftContext_.clear();
        syncedRightContext_.clear();
        hasSyncedContext_ = false;
        wowtype_session_set_context(state->session_, "");
        wowtype_session_set_right_context(state->session_, "");
    } else {
        const char *curInput = wowtype_session_input(state->session_);
        bool isComposing = curInput && curInput[0] != '\0';
        // 单源上下文原则：set_context 与 k.prev_char 必须来自同一份左文，防止双源不一致触发
        // session.rs::check_context 把整段 160 字左文截断成单字。
        if (!isComposing && hasSyncedContext_) {
            wowtype_session_set_context(state->session_, syncedLeftContext_.c_str());
            wowtype_session_set_right_context(state->session_, syncedRightContext_.c_str());
            uint32_t cp = lastUtf8Codepoint(syncedLeftContext_);
            if (cp != 0) {
                k.prev_char = cp;
            }
            uint32_t nextCp = firstUtf8Codepoint(syncedRightContext_);
            if (nextCp != 0) {
                k.next_char = nextCp;
            }
            k.hints |= WOWTYPE_KEY_HINT_SURROUNDING | WOWTYPE_KEY_HINT_NEXT_CHAR;
        } else if (!isComposing &&
                   ic->capabilityFlags().test(CapabilityFlag::SurroundingText) &&
                   ic->surroundingText().isValid()) {
            const auto &text = ic->surroundingText().text();
            unsigned int cursor = ic->surroundingText().cursor();
            if (utf8::validate(text)) {
                size_t totalChars = utf8::length(text);
                if (cursor <= totalChars) {
                    auto bytePos = utf8::ncharByteLength(text.begin(), cursor);
                    if (static_cast<size_t>(bytePos) <= text.size()) {
                        std::string left = text.substr(0, static_cast<size_t>(bytePos));
                        if (cursor > 160) {
                            auto cut = utf8::ncharByteLength(left.begin(), cursor - 160);
                            if (cut > 0 && static_cast<size_t>(cut) <= left.size()) {
                                left.erase(0, static_cast<size_t>(cut));
                            }
                        }
                        std::string right = text.substr(static_cast<size_t>(bytePos));
                        size_t rightChars = totalChars - cursor;
                        if (rightChars > 24) {
                            auto cut = utf8::ncharByteLength(right.begin(), 24);
                            if (cut > 0 && static_cast<size_t>(cut) <= right.size()) {
                                right.erase(static_cast<size_t>(cut));
                            }
                        }
                        wowtype_session_set_context(state->session_, left.c_str());
                        wowtype_session_set_right_context(state->session_, right.c_str());
                        uint32_t cp = lastUtf8Codepoint(left);
                        if (cp != 0) {
                            k.prev_char = cp;
                        }
                        uint32_t nextCp = firstUtf8Codepoint(right);
                        if (nextCp != 0) {
                            k.next_char = nextCp;
                        }
                        k.hints |= WOWTYPE_KEY_HINT_SURROUNDING | WOWTYPE_KEY_HINT_NEXT_CHAR;
                    }
                }
            }
        }
    }

    if (!event.isRelease()) {
        // 用户已开始敲下一个键，丢弃尚未开始的旧联想请求并使运行中/就绪旧结果失效
        std::lock_guard<std::mutex> alk(assocMu_);
        assocHasPending_ = false;
        assocRunningToken_.clear();
        assocReadyToken_.clear();
        assocReadyItems_.clear();
    }
    if (!event.isRelease() && !pendingSpatialAlts_.empty()) {
        wowtype_session_set_next_spatial(state->session_, pendingSpatialAlts_.c_str());
        pendingSpatialAlts_.clear();
    }
    const WowtypeFrame *frame = wowtype_session_key(state->session_, &k);
    if (frame) {
        applyFrame(ic, state, frame);
        if (frame->handled) {
            event.filterAndAccept();
        } else if (!event.isRelease() && !isSensitive && hasSyncedContext_) {
            bool hasCtrlAlt = (k.modifiers & (WOWTYPE_MOD_CTRL | WOWTYPE_MOD_ALT | WOWTYPE_MOD_SUPER)) != 0;
            if (!hasCtrlAlt && k.keysym == FcitxKey_BackSpace) {
                popLastUtf8Char(syncedLeftContext_);
            } else if (!hasCtrlAlt && k.keysym >= 0x20 && k.keysym <= 0x7E) {
                char ch[2] = {static_cast<char>(k.keysym), '\0'};
                appendUtf8Capped(syncedLeftContext_, ch, 160);
            } else if (!hasCtrlAlt && k.keysym >= FcitxKey_KP_0 && k.keysym <= FcitxKey_KP_9) {
                char ch[2] = {static_cast<char>('0' + (k.keysym - FcitxKey_KP_0)), '\0'};
                appendUtf8Capped(syncedLeftContext_, ch, 160);
            } else if (!hasCtrlAlt && k.keysym == FcitxKey_KP_Decimal) {
                appendUtf8Capped(syncedLeftContext_, ".", 160);
            } else if (hasCtrlAlt ||
                       k.keysym == FcitxKey_Return || k.keysym == FcitxKey_KP_Enter ||
                       k.keysym == FcitxKey_Escape || k.keysym == FcitxKey_Tab ||
                       k.keysym == FcitxKey_Left || k.keysym == FcitxKey_Right ||
                       k.keysym == FcitxKey_Up || k.keysym == FcitxKey_Down ||
                       k.keysym == FcitxKey_Home || k.keysym == FcitxKey_End ||
                       k.keysym == FcitxKey_Delete) {
                syncedLeftContext_.clear();
                syncedRightContext_.clear();
                hasSyncedContext_ = false;
            }
        }
    }
}

void WowTypeEngine::chooseCandidate(InputContext *ic, size_t globalIndex) {
    if (!ic) return;
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->session_) return;
    const WowtypeFrame *frame = wowtype_session_choose(state->session_, globalIndex);
    applyFrame(ic, state, frame);
}

void WowTypeEngine::forgetCandidate(InputContext *ic, size_t globalIndex) {
    if (!ic) return;
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->session_) return;
    const WowtypeFrame *frame = wowtype_session_forget(state->session_, globalIndex);
    applyFrame(ic, state, frame);
}

void WowTypeEngine::changePage(InputContext *ic, bool backward) {
    if (!ic) return;
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->session_) return;
    WowtypeKey k{};
    k.size = sizeof(WowtypeKey);
    k.action = backward ? WOWTYPE_KEY_ACTION_PREV_PAGE : WOWTYPE_KEY_ACTION_NEXT_PAGE;
    const WowtypeFrame *frame = wowtype_session_key(state->session_, &k);
    applyFrame(ic, state, frame);
}

} // namespace fcitx

FCITX_ADDON_FACTORY(fcitx::WowTypeEngineFactory);
