/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#ifndef FCITX5_ANDROID_WOWTYPE_H
#define FCITX5_ANDROID_WOWTYPE_H

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <thread>
#include <vector>

#include <fcitx-config/configuration.h>
#include <fcitx/action.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>

#include "wowtype_core.h"

namespace fcitx {

FCITX_CONFIGURATION(WowTypeAssociateResult,
                    Option<std::string> items{this, "Items", "Items", ""};);

class Instance;
class WowTypeEngine;

struct WowTypeState : public InputContextProperty {
    explicit WowTypeState(WowTypeEngine *engine);
    ~WowTypeState() override;

    WowtypeSession *session_ = nullptr;
    bool engineAttached_ = false;
    bool sensitiveSuppressed_ = false;
    bool passwordHalfwidth_ = false;
};

class WowTypeEngine final : public InputMethodEngineV2 {
public:
    explicit WowTypeEngine(Instance *instance);
    ~WowTypeEngine() override;

    Instance *instance() { return instance_; }

    void keyEvent(const InputMethodEntry &entry, KeyEvent &event) override;
    void activate(const InputMethodEntry &entry, InputContextEvent &event) override;
    void deactivate(const InputMethodEntry &entry, InputContextEvent &event) override;
    void reset(const InputMethodEntry &entry, InputContextEvent &event) override;
    void save() override;
    void setSubConfig(const std::string &path, const RawConfig &config) override;
    const Configuration *getSubConfig(const std::string &path) const override;

    void chooseCandidate(InputContext *ic, size_t globalIndex);
    void forgetCandidate(InputContext *ic, size_t globalIndex);
    void changePage(InputContext *ic, bool backward);

    WowtypeSessionConfig sessionConfig(bool sensitive = false, bool forceHalfwidth = false) const;
    WowtypeEngineHandle *waitEngineReady(int timeoutMs);

private:
    void loadEngineBackground();
    void associateWorkerLoop();
    void applyIniConfigLocked(WowtypeEngineHandle *eng);
    void reloadPunctConfig();
    void reconfigureActiveSessions();
    void loadCustomPhrasesLocked(WowtypeEngineHandle *eng);
    void loadExtraDictsLocked(WowtypeEngineHandle *eng);
    void importRimeUserdbOnceLocked(WowtypeEngineHandle *eng);
    void syncUserDataLocked(WowtypeEngineHandle *eng);
    void applyFrame(InputContext *ic, WowTypeState *state, const WowtypeFrame *frame);
    void maybePersistLearning(bool forgot, bool learned);
    void updateTradAction(InputContext *ic);

    Instance *instance_;
    FactoryFor<WowTypeState> factory_;
    SimpleAction tradAction_;

    std::string dataDir_;
    std::string userDir_;
    std::string rimeDir_;

    mutable std::shared_mutex engineMu_;
    std::condition_variable_any engineCv_;
    WowtypeEngineHandle *engine_ = nullptr;
    bool loadFinished_ = false;
    std::thread loaderThread_;

    // 独立后台联想线程，彻底避免 NNLM 联想占用 fcitx 主按键队列
    struct AssocRequest {
        std::string token;
        std::string left;
        std::string right;
        size_t limit = 16;
    };
    mutable std::mutex assocMu_;
    std::condition_variable assocCv_;
    bool assocStop_ = false;
    bool assocHasPending_ = false;
    AssocRequest assocPending_;
    std::string assocRunningToken_;
    std::string assocReadyToken_;
    std::string assocReadyItems_;
    std::thread assocThread_;

    std::string syncedLeftContext_;
    std::string syncedRightContext_;
    bool hasSyncedContext_ = false;
    std::string pendingSpatialAlts_;
    mutable WowTypeAssociateResult lastAssociateResult_;
    mutable WowTypeAssociateResult lastT9SyllablesResult_;

    std::atomic<bool> traditional_{false};
    std::atomic<bool> t9Mode_{false};
    std::atomic<bool> autoConvertSymbol_{true};
    std::atomic<bool> autoPairPunct_{true};
    int learnedSinceSave_ = 0;
    uint64_t lastSaveMs_ = 0;
};

class WowTypeEngineFactory : public AddonFactory {
public:
    AddonInstance *create(AddonManager *manager) override {
        return new WowTypeEngine(manager->instance());
    }
};

} // namespace fcitx

#endif // FCITX5_ANDROID_WOWTYPE_H
