cmake_minimum_required(VERSION 3.21)
project(tomospeak VERSION 0.5.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)
set(CMAKE_AUTOUIC ON)
set(CMAKE_AUTORCC ON)

find_package(Qt6 REQUIRED COMPONENTS Widgets)

option(TOMOSPEAK_WITH_CORE "链接 Rust core（需要 cargo）" ON)

add_executable(tomospeak
    src/main.cpp
    src/ui/Theme.h
    src/ui/Theme.cpp
    src/ui/MainWindow.h
    src/ui/MainWindow.cpp
    src/ui/ChatDialog.cpp
    src/bridge/TsBackend.h
    src/bridge/MockBackend.h
    src/bridge/MockBackend.cpp
    src/bridge/FfiBackend.h
    src/bridge/FfiBackend.cpp
    src/ui/widgets/FlowLayout.h
    src/ui/widgets/FlowLayout.cpp
    src/ui/widgets/AvatarChip.h
    src/ui/widgets/AvatarChip.cpp
    src/ui/widgets/UserVolumeSlider.h
    src/ui/widgets/UserVolumeSlider.cpp
    src/ui/widgets/GateSlider.h
    src/ui/widgets/GateSlider.cpp
)

if(TOMOSPEAK_WITH_CORE)
    find_program(CARGO_EXECUTABLE cargo REQUIRED)
    if(WIN32)
        # 独立 cargo 缓存目录，避免与 WSL/Linux 构建互相作废
        add_custom_target(core_build
            COMMAND ${CMAKE_COMMAND} -E env
                    "CARGO_TARGET_DIR=${CMAKE_CURRENT_SOURCE_DIR}/core/target-windows"
                    ${CARGO_EXECUTABLE} build --release
            WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/core
            COMMENT "cargo build --release (tomospeak_core, target-windows)"
            VERBATIM
        )
    else()
        add_custom_target(core_build
            COMMAND ${CARGO_EXECUTABLE} build --release
            WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/core
            COMMENT "cargo build --release (tomospeak_core)"
            VERBATIM
        )
    endif()
    add_library(tomospeak_core STATIC IMPORTED GLOBAL)
    # Windows MSVC: rustc names the staticlib "tomospeak_core.lib"; elsewhere
    # it is "libtomospeak_core.a". Windows builds use their own cargo target
    # dir (target-windows) so WSL/Linux and Windows builds never clobber each
    # other's caches when sharing one checkout.
    if(WIN32)
        set(TOMOSPEAK_CORE_TARGET_DIR core/target-windows)
        set(TOMOSPEAK_CORE_LIB
            ${CMAKE_CURRENT_SOURCE_DIR}/${TOMOSPEAK_CORE_TARGET_DIR}/release/tomospeak_core.lib)
    else()
        set(TOMOSPEAK_CORE_TARGET_DIR core/target)
        set(TOMOSPEAK_CORE_LIB
            ${CMAKE_CURRENT_SOURCE_DIR}/${TOMOSPEAK_CORE_TARGET_DIR}/release/libtomospeak_core.a)
    endif()
    set_target_properties(tomospeak_core PROPERTIES
        IMPORTED_LOCATION ${TOMOSPEAK_CORE_LIB}
        IMPORTED_LOCATION_RELEASE ${TOMOSPEAK_CORE_LIB}
    )
    add_dependencies(tomospeak_core core_build)
    target_compile_definitions(tomospeak PRIVATE TOMOSPEAK_WITH_CORE=1)
    # Windows：Opus 由 audiopus_sys 自带源码静态编译进 core；
    # Rust std/cpal(WASAPI) 需要的 Windows 系统库手动补齐。
    if(WIN32)
        target_link_libraries(tomospeak PRIVATE tomospeak_core
            ws2_32 userenv bcrypt ntdll advapi32 ole32 oleaut32 uuid winmm)
    else()
        target_link_libraries(tomospeak PRIVATE tomospeak_core opus pulse asound pthread dl m)
    endif()
endif()

target_include_directories(tomospeak PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/core/include
)
target_compile_definitions(tomospeak PRIVATE
    TOMOSPEAK_SOURCE_DIR="${CMAKE_CURRENT_SOURCE_DIR}"
    TOMOSPEAK_VERSION="${PROJECT_VERSION}"
)
target_link_libraries(tomospeak PRIVATE Qt6::Widgets)

# Windows：GUI 子系统（双击 exe 不弹黑窗口；EntryPointPrivate 提供 main→WinMain 适配）
if(WIN32)
    set_target_properties(tomospeak PROPERTIES WIN32_EXECUTABLE ON)
    target_link_libraries(tomospeak PRIVATE Qt6::EntryPointPrivate)
endif()

# 构建后把 styles/assets 拷到可执行文件旁，exe 目录即可独立运行
add_custom_command(TARGET tomospeak POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E copy_directory
            ${CMAKE_CURRENT_SOURCE_DIR}/styles $<TARGET_FILE_DIR:tomospeak>/styles
    COMMAND ${CMAKE_COMMAND} -E copy_directory
            ${CMAKE_CURRENT_SOURCE_DIR}/assets $<TARGET_FILE_DIR:tomospeak>/assets
    COMMENT "Copy styles & assets next to the executable"
    VERBATIM
)

# Rust core（core/）由 cargo 独立构建；C ABI 链接在 FfiBackend 落地时接入。
