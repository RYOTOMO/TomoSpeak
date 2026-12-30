#include "FlowLayout.h"
#include <QWidget>

FlowLayout::FlowLayout(QWidget* parent, int margin, int spacing) : QLayout(parent) {
    setContentsMargins(margin, margin, margin, margin);
    m_spacing = spacing;
}

FlowLayout::~FlowLayout() {
    qDeleteAll(m_items);
}

void FlowLayout::addItem(QLayoutItem* item) { m_items.append(item); }

int FlowLayout::heightForWidth(int w) const {
    return doLayout(QRect(0, 0, w, 0), true);
}

QSize FlowLayout::minimumSize() const {
    QSize s;
    for (QLayoutItem* item : m_items)
        s = s.expandedTo(item->minimumSize());
    const QMargins m = contentsMargins();
    s += QSize(m.left() + m.right(), m.top() + m.bottom());
    return s;
}

void FlowLayout::setGeometry(const QRect& rect) {
    QLayout::setGeometry(rect);
    doLayout(rect, false);
}

int FlowLayout::doLayout(const QRect& rect, bool testOnly) const {
    const QMargins m = contentsMargins();
    const QRect effective = rect.adjusted(m.left(), m.top(), -m.right(), -m.bottom());
    int x = effective.x();
    int y = effective.y();
    int lineHeight = 0;

    for (QLayoutItem* item : m_items) {
        const QWidget* w = item->widget();
        const int spaceX = m_spacing;
        const int spaceY = m_spacing;
        int nextX = x + item->sizeHint().width() + spaceX;
        if (nextX - spaceX > effective.right() && lineHeight > 0) {
            x = effective.x();
            y = y + lineHeight + spaceY;
            nextX = x + item->sizeHint().width() + spaceX;
            lineHeight = 0;
        }
        if (!testOnly)
            item->setGeometry(QRect(QPoint(x, y), item->sizeHint()));
        x = nextX;
        lineHeight = qMax(lineHeight, w ? w->height() : item->sizeHint().height());
    }
    return y + lineHeight - rect.y() + m.bottom();
}
