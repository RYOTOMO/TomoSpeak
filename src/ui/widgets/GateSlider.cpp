#include "GateSlider.h"
#include "ui/Theme.h"
#include <QMouseEvent>
#include <QPainter>

namespace {
constexpr float kMinDb = -50.f;
constexpr float kMaxDb = 50.f;
constexpr int kMarginX = 26;
}

GateSlider::GateSlider(QWidget* parent) : QWidget(parent) {
    setObjectName(QStringLiteral("GateSlider"));
    setMouseTracking(true);
    setCursor(Qt::PointingHandCursor);
    /* 轨道 + 下方刻度文字需要的高度：高度不足时保持可读，不再被挤压 */
    setMinimumHeight(46);
}

void GateSlider::setThresholdDb(float db) {
    db = qBound(kMinDb, db, kMaxDb);
    if (qFuzzyCompare(db, m_threshold))
        return;
    m_threshold = db;
    update();
    emit thresholdChanged(db);
}

void GateSlider::setLevel(float norm) {
    norm = qBound(0.f, norm, 1.f);
    if (qFuzzyCompare(norm, m_level))
        return;
    m_level = norm;
    update();
}

int GateSlider::dbToX(float db) const {
    const int w = width() - 2 * kMarginX;
    return kMarginX + int((db - kMinDb) / (kMaxDb - kMinDb) * w);
}

float GateSlider::xToDb(int x) const {
    const int w = width() - 2 * kMarginX;
    return kMinDb + float(qBound(0, x - kMarginX, w)) / w * (kMaxDb - kMinDb);
}

void GateSlider::mousePressEvent(QMouseEvent* e) { updateFromPos(e->pos()); }
void GateSlider::mouseMoveEvent(QMouseEvent* e) {
    if (e->buttons() & Qt::LeftButton)
        updateFromPos(e->pos());
}

void GateSlider::updateFromPos(const QPoint& pos) {
    const float db = qRound(xToDb(pos.x()) / 1.f);
    setThresholdDb(db);
}

void GateSlider::paintEvent(QPaintEvent*) {
    QPainter p(this);
    p.setRenderHint(QPainter::Antialiasing);
    const Theme& t = Theme::instance();

    const int grooveY = height() / 2 - 4;
    const int grooveH = 8;
    const QRect groove(kMarginX, grooveY, width() - 2 * kMarginX, grooveH);

    /* 轨道 */
    p.setPen(Qt::NoPen);
    p.setBrush(t.color(QStringLiteral("border")));
    p.drawRoundedRect(groove, 4, 4);

    /* 实时电平填充：0..1 映射 -50..0 dB */
    const float levelDb = kMinDb + m_level * (0.f - kMinDb);
    QRect levelRect = groove;
    levelRect.setRight(dbToX(levelDb));
    if (levelRect.width() > 0) {
        p.setBrush(t.color(QStringLiteral("accent-soft")));
        p.drawRoundedRect(levelRect, 4, 4);
    }

    /* 刻度与数值 */
    QFont f = font();
    f.setPixelSize(9);
    p.setFont(f);
    p.setPen(t.color(QStringLiteral("subtext0")));
    p.setBrush(Qt::NoBrush);
    for (int db = -50; db <= 50; db += 5) {
        const int x = dbToX(float(db));
        const bool major = db % 10 == 0;
        const int tickH = major ? 6 : 3;
        p.setPen(QPen(t.color(QStringLiteral("subtext0")), 1));
        p.drawLine(x, grooveY + grooveH, x, grooveY + grooveH + tickH);
        if (major) {
            const QString label = db > 0 ? QString::number(db) : (db < 0 ? QStringLiteral("%1").arg(db) : QStringLiteral("0"));
            p.drawText(QRect(x - 14, grooveY + grooveH + tickH, 28, 10),
                       Qt::AlignCenter, label);
        }
    }

    /* 门限手柄 */
    const int hx = dbToX(m_threshold);
    QRect handle(hx - 5, grooveY - 8, 10, grooveH + 16);
    p.setPen(QPen(t.color(QStringLiteral("base")), 2));
    p.setBrush(t.color(QStringLiteral("accent")));
    p.drawRoundedRect(handle, 4, 4);
}
