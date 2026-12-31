#include "ui/MainWindow.h"
#include "ui/Theme.h"
#include <QApplication>
#include <QDir>
#include <QFile>
#include <QFontDatabase>
#include <QTimer>

int main(int argc, char* argv[]) {
    QApplication app(argc, argv);
    app.setApplicationName(QStringLiteral("tomospeak"));
    app.setOrganizationName(QStringLiteral("tomospeak"));

    /* 字体：内置 Inter（西文），中文回退 Noto Sans CJK SC。
     * 优先可执行文件旁的 assets/（Windows 部署），开发时回退源码目录。 */
    {
        const QString fontPath = QDir(QCoreApplication::applicationDirPath())
                                     .absoluteFilePath(QStringLiteral("assets/fonts/InterVariable.ttf"));
        const QString devPath = QStringLiteral(TOMOSPEAK_SOURCE_DIR "/assets/fonts/InterVariable.ttf");
        QFontDatabase::addApplicationFont(QFile::exists(fontPath) ? fontPath : devPath);
    }
    QFont f(QStringLiteral("Inter"));
    f.setFamilies({QStringLiteral("Inter"), QStringLiteral("Noto Sans CJK SC"),
                   QStringLiteral("Microsoft YaHei")});
    f.setPixelSize(13);
    app.setFont(f);

    /* 样式目录：优先找可执行文件旁的（需含 app.qss.template，防止
     * windeployqt 的 styles\ 插件目录撞名后误判），开发时回退到源码目录 */
    QString stylesDir = QDir(QCoreApplication::applicationDirPath())
                            .absoluteFilePath(QStringLiteral("styles"));
    if (!QFile::exists(stylesDir + QStringLiteral("/app.qss.template")))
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

    /* 开发辅助：--screenshot=path 等待渲染后截图退出，用于离屏检查样式。
     * 若有可见对话框（TOMOSPEAK_DEV_SHOW 打开的弹窗），优先截对话框。 */
    const int shotIdx = args.indexOf(QStringLiteral("--screenshot"));
    if (shotIdx >= 0 && shotIdx + 1 < args.size()) {
        const QString path = args[shotIdx + 1];
        QTimer::singleShot(2000, &app, [&w, path, &app] {
            QWidget* target = &w;
            const auto tops = QApplication::topLevelWidgets();
            for (QWidget* t : tops) {
                if (t == &w || !t->isVisible())
                    continue;
                if (qobject_cast<QDialog*>(t))
                    target = t; /* 可见对话框优先 */
            }
            target->grab().save(path);
            app.quit();
        });
    }
    return app.exec();
}
