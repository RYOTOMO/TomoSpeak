#pragma once
#include <QColor>
#include <QHash>
#include <QString>

/*
 * Theme — 加载 styles/app.qss.template + theme-*.json，
 * 把 @token@ 占位符替换成具体颜色后应用到整个应用。
 * 自绘控件通过 color(token) 取当前主题的颜色。
 */
class Theme {
public:
    static Theme& instance();

    bool load(const QString& stylesDir);
    void apply(const QString& themeName); /* "light" | "dark" */
    QString current() const { return m_current; }

    QColor color(const QString& token) const;
    QString substitute(const QString& text) const;

private:
    Theme() = default;
    QString m_template;
    QHash<QString, QString> m_tokens; /* 当前主题 token → hex */
    QString m_current = QStringLiteral("light");
};
