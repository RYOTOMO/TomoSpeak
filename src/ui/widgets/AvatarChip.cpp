#include "AvatarChip.h"
#include "ui/Theme.h"
#include <QPainter>
#include <QPainterPath>

namespace {
/* web-tracking 的 14 色 accent 色板：Latte / Mocha */
const QStringList kLatteAccents = {
    QStringLiteral("#dc8a78"), QStringLiteral("#dd7878"), QStringLiteral("#ea76cb"),
    QStringLiteral("#8839ef"), QStringLiteral("#d20f39"), QStringLiteral("#e64553"),
    QStringLiteral("#fe640b"), QStringLiteral("#df8e1d"), QStringLiteral("#40a02b"),
    QStringLiteral("#179299"), QStringLiteral("#04a5e5"), QStringLiteral("#209fb5"),
    QStringLiteral("#1e66f5"), QStringLiteral("#7287fd")};
const QStringList kMochaAccents = {
    QStringLiteral("#f5e0dc"), QStringLiteral("#f2cdcd"), QStringLiteral("#f5c2e7"),
    QStringLiteral("#cba6f7"), QStringLiteral("#f38ba8"), QStringLiteral("#eba0ac"),
    QStringLiteral("#fab387"), QStringLiteral("#f9e2af"), QStringLiteral("#a6e3a1"),
    QStringLiteral("#94e2d5"), QStringLiteral("#89dceb"), QStringLiteral("#74c7ec"),
    QStringLiteral("#89b4fa"), QStringLiteral("#b4befe")};
} // namespace

AvatarChip::AvatarChip(QWidget* parent) : QPushButton(parent) {
    setCursor(Qt::PointingHandCursor);
    setFlat(true);
    setFixedSize(36, 36);
    setObjectName(QStringLiteral("AvatarChip"));
}

void AvatarChip::setNickname(const QString& nickname) {
    if (m_nickname == nickname)
        return;
    m_nickname = nickname;
    updateToolTip();
    refresh();
    update();
}

void AvatarChip::setTalking(bool talking) {
    if (m_talking == talking)
        return;
    m_talking = talking;
    updateToolTip();
    update();
}

void AvatarChip::setWhispering(bool whispering) {
    if (m_whispering == whispering)
        return;
    m_whispering = whispering;
    updateToolTip();
    update();
}

void AvatarChip::updateToolTip() {
    QString tip = m_nickname;
    if (m_whispering)
        tip += QStringLiteral(" · 私语中");
    setToolTip(tip);
}

void AvatarChip::refresh() {
    const QString c = m_nickname.isEmpty()
                          ? QStringLiteral("?")
                          : QString(m_nickname.at(0)).toUpper();
    setText(c);
}

QColor AvatarChip::colorForNickname(const QString& nickname) {
    const int idx = int(qHash(nickname) % 14);
    const QStringList& palette = Theme::instance().current() == QStringLiteral("dark")
                                     ? kMochaAccents
                                     : kLatteAccents;
    return QColor(palette[idx]);
}

void AvatarChip::paintEvent(QPaintEvent*) {
    QPainter p(this);
    p.setRenderHint(QPainter::Antialiasing);

    const QRectF r = rect().adjusted(3, 3, -3, -3);
    const QColor bg = colorForNickname(m_nickname);

    QPainterPath path;
    path.addEllipse(r);

    p.save();
    p.setClipPath(path);
    p.fillRect(rect(), bg);
    if (isDown() || isChecked())
        p.fillRect(rect(), QColor(0, 0, 0, 40));
    p.restore();

    if (m_whispering) {
        /* 私语：外圈虚线（桃色），与普通说话的实线强调环区分 */
        const QColor whisperColor = Theme::instance().current() == QStringLiteral("dark")
                                        ? QColor(QStringLiteral("#fab387"))
                                        : QColor(QStringLiteral("#fe640b"));
        QPen pen(whisperColor, 2.0, Qt::DashLine);
        pen.setCapStyle(Qt::RoundCap);
        p.setPen(pen);
        p.setBrush(Qt::NoBrush);
        p.drawEllipse(rect().adjusted(1.2, 1.2, -1.2, -1.2));
    }
    if (m_talking) {
        const QRectF talkRing = rect().adjusted(1.8, 1.8, -1.8, -1.8);
        QPen pen(Theme::instance().color(QStringLiteral("accent")), 2.4);
        p.setPen(pen);
        p.setBrush(Qt::NoBrush);
        p.drawEllipse(talkRing);
    }

    if (!text().isEmpty()) {
        QFont f = font();
        f.setBold(true);
        f.setPixelSize(qRound(r.height() * 0.42));
        p.setFont(f);
        p.setPen(Theme::instance().color(QStringLiteral("base")));
        p.drawText(r, Qt::AlignCenter, text());
    }
}
