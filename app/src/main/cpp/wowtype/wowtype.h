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
#include <string>
#include <thread>
#include <vector>

#include <fcitx/action.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>

#include "wowtype_core.h"

namespace fcitx {

class Instance;
class WowTypeEngine;

struct WowTypeState : public InputContextProperty {
    explicit WowTypeState(WowTypeEngine *engine);
    ~WowTypeState() override;

    WowtypeSession *session_ = nullptr;
    bool engineAttached_ = false;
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

    void chooseCandidate(InputContext *ic, size_t globalIndex);
    void forgetCandidate(InputContext *ic, size_t globalIndex);
    void changePage(InputContext *ic, bool backward);

    WowtypeSessionConfig sessionConfig() const;
    WowtypeEngineHandle *waitEngineReady(int timeoutMs);

private:
    void loadEngineBackground();
    void applyIniConfigLocked(WowtypeEngineHandle *eng);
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

    std::mutex engineMu_;
    std::condition_variable engineCv_;
    WowtypeEngineHandle *engine_ = nullptr;
    bool loadFinished_ = false;
    std::thread loaderThread_;

    std::atomic<bool> traditional_{false};
    int learnedSinceSave_ = 0;
};

class WowTypeEngineFactory : public AddonFactory {
public:
    AddonInstance *create(AddonManager *manager) override {
        return new WowTypeEngine(manager->instance());
    }
};

} // namespace fcitx

#endif // FCITX5_ANDROID_WOWTYPE_H
