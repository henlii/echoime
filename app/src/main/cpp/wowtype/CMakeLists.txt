# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors

add_definitions(-DFCITX_GETTEXT_DOMAIN=\"fcitx5-android\")

set(WOWTYPE_LIB_PATH "${CMAKE_CURRENT_SOURCE_DIR}/../prebuilt/wowtype/${ANDROID_ABI}/libwowtype_core.a")
set(WOWTYPE_INC_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../../../../desktop/third_party/wowtype-core/include")

add_library(WowTypeCore_static STATIC IMPORTED)
set_target_properties(WowTypeCore_static PROPERTIES
        IMPORTED_LOCATION "${WOWTYPE_LIB_PATH}"
        INTERFACE_INCLUDE_DIRECTORIES "${WOWTYPE_INC_DIR}"
)

add_library(wowtype MODULE wowtype.cpp)
target_include_directories(wowtype PRIVATE "${WOWTYPE_INC_DIR}")
target_link_libraries(wowtype
        Fcitx5::Core
        Fcitx5::Utils
        WowTypeCore_static
        log
        m
        dl
)

fcitx5_translate_desktop_file(wowtype.conf.in wowtype.conf)
configure_file(wowtype-addon.conf.in.in wowtype-addon.conf.in @ONLY)
fcitx5_translate_desktop_file("${CMAKE_CURRENT_BINARY_DIR}/wowtype-addon.conf.in" wowtype-addon.conf)

install(FILES "${CMAKE_CURRENT_BINARY_DIR}/wowtype.conf"
        DESTINATION "${FCITX_INSTALL_PKGDATADIR}/inputmethod"
        COMPONENT config)
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/wowtype-addon.conf"
        RENAME wowtype.conf
        DESTINATION "${FCITX_INSTALL_PKGDATADIR}/addon"
        COMPONENT config)
