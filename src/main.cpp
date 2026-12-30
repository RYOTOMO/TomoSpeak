#include "ui/MainWindow.h"
#include "ui/Theme.h"
#include <QApplication>
#include <QDir>
#include <QFontDatabase>
#include <QTimer>

int main(int argc, char* argv[]) {
    QApplication app(argc, argv);
    app.setApplicationName(QStringLiteral("tomospeak"));
    app.setOrganizationName(QStringLiteral("tomospeak"));

    /* 字体：内置 Inter（西文），中文回退 Noto Sans CJK SC */
    QFontDatabase::addApplicationFont(QStringLiteral("assets/fonts/InterVariable.ttf"));
    QFont f(QStringLiteral("Inter"));
    f.setFamilies({QStringLiteral("Inter"), QStringLiteral("Noto Sans CJK SC"),
                   QStringLiteral("Microsoft YaHei")});
    f.setPixelSize(13);
    app.setFont(f);

    /* 样式目录：优先找可执行文件旁的，开发时回退到源码目录 */
    QString stylesDir = QDir(QCoreApplication::applicationDirPath())
                            .absoluteFilePath(QStringLiteral("styles"));
    if (!QDir(stylesDir).exists())
        stylesDir = QStringLiteral(TOMOSPEAK_SOURCE_DIR "/styles");
    app.setProperty("tomospeak/stylesDir", stylesDir);
    Theme::instance().load(stylesDir);

    const QStringList args = app.arguments();

    const QString theme = args.contains(QStringLiteral("--dark"))
                              ? QStringLiteral("dark")
                              : QSettings(QSettings::NativeFormat, QSettings::UserScope,
                                          QStringLiteral("tomospeak"), QStringLiteral("tomospeak"))
                                    .value(QStringLiteral("ui/theme"), QStringLiteral("light"))
                                    .toString();
    Theme::instance().apply(theme);

    MainWindow w;
    w.show();

    /* 开发辅助：--screenshot=path 等待渲染后截图退出，用于离屏检查样式 */
    const int shotIdx = args.indexOf(QStringLiteral("--screenshot"));
    if (shotIdx >= 0 && shotIdx + 1 < args.size()) {
        const QString path = args[shotIdx + 1];
        QTimer::singleShot(2000, &app, [&w, path, &app] {
            w.grab().save(path);
            app.quit();
        });
    }
    return app.exec();
}
