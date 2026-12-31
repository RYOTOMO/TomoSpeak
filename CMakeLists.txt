cmake_minimum_required(VERSION 3.21)
project(tomospeak VERSION 0.1.0 LANGUAGES CXX)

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
    add_custom_target(core_build
        COMMAND ${CARGO_EXECUTABLE} build --release
        WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/core
        COMMENT "cargo build --release (tomospeak_core)"
        VERBATIM
    )
    add_library(tomospeak_core STATIC IMPORTED GLOBAL)
    set_target_properties(tomospeak_core PROPERTIES
        IMPORTED_LOCATION ${CMAKE_CURRENT_SOURCE_DIR}/core/target/release/libtomospeak_core.a
    )
    add_dependencies(tomospeak_core core_build)
    target_compile_definitions(tomospeak PRIVATE TOMOSPEAK_WITH_CORE=1)
    target_link_libraries(tomospeak PRIVATE tomospeak_core opus pulse asound pthread dl m)
endif()

target_include_directories(tomospeak PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/core/include
)
target_compile_definitions(tomospeak PRIVATE
    TOMOSPEAK_SOURCE_DIR="${CMAKE_CURRENT_SOURCE_DIR}"
)
target_link_libraries(tomospeak PRIVATE Qt6::Widgets)

# Rust core（core/）由 cargo 独立构建；C ABI 链接在 FfiBackend 落地时接入。
