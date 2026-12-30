#include "Theme.h"
#include <QApplication>
#include <QFile>
#include <QJsonDocument>
#include <QJsonObject>

Theme& Theme::instance() {
    static Theme t;
    return t;
}

bool Theme::load(const QString& stylesDir) {
    QFile tpl(stylesDir + QStringLiteral("/app.qss.template"));
    if (!tpl.open(QIODevice::ReadOnly | QIODevice::Text))
        return false;
    m_template = QString::fromUtf8(tpl.readAll());
    tpl.close();

    /* 先加载浅色，保证 color() 随时可用 */
    apply(QStringLiteral("light"));
    return true;
}

void Theme::apply(const QString& themeName) {
    QString dir = qApp->property("tomospeak/stylesDir").toString();
    QFile f(QStringLiteral("%1/theme-%2.json").arg(dir, themeName));
    if (!f.open(QIODevice::ReadOnly | QIODevice::Text))
        return;
    const QJsonObject obj = QJsonDocument::fromJson(f.readAll()).object();
    f.close();

    m_tokens.clear();
    for (auto it = obj.begin(); it != obj.end(); ++it)
        m_tokens.insert(it.key(), it.value().toString());
    /* 字体栈不随主题变化，直接并入 token 表一起替换 */
    m_tokens.insert(QStringLiteral("font-stack"),
                    QStringLiteral("Inter, 'Noto Sans CJK SC', 'Microsoft YaHei', sans-serif"));
    m_current = themeName;

    qApp->setStyleSheet(substitute(m_template));
}

QColor Theme::color(const QString& token) const {
    return QColor(m_tokens.value(token, QStringLiteral("#ff00ff")));
}

QString Theme::substitute(const QString& text) const {
    QString out = text;
    for (auto it = m_tokens.begin(); it != m_tokens.end(); ++it) {
        const QString key = QStringLiteral("@%1@").arg(it.key());
        if (out.contains(key))
            out.replace(key, it.value());
    }
    return out;
}
