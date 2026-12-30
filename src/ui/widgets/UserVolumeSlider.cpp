#include "UserVolumeSlider.h"
#include "ui/Theme.h"
#include <QHBoxLayout>
#include <QStyle>

UserVolumeSlider::UserVolumeSlider(QWidget* parent) : QWidget(parent) {
    setObjectName(QStringLiteral("UserVolumeSlider"));
    setAttribute(Qt::WA_StyledBackground, true);

    m_negLabel = new QLabel(QStringLiteral("-dB"), this);
    m_posLabel = new QLabel(QStringLiteral("+dB"), this);
    for (auto* l : {m_negLabel, m_posLabel}) {
        l->setFixedWidth(34);
        l->setAlignment(Qt::AlignCenter);
    }

    m_slider = new QSlider(Qt::Horizontal, this);
    m_slider->setRange(-30, 30);
    m_slider->setValue(0);
    m_slider->setPageStep(1);
    m_slider->setCursor(Qt::PointingHandCursor);

    auto* lay = new QHBoxLayout(this);
    lay->setContentsMargins(0, 0, 0, 0);
    lay->setSpacing(6);
    lay->addWidget(m_negLabel);
    lay->addWidget(m_slider, 1);
    lay->addWidget(m_posLabel);

    connect(m_slider, &QSlider::valueChanged, this, [this] {
        updateLabels();
        emit volumeChanged(m_userId, valueDb());
    });
    updateLabels();
}

void UserVolumeSlider::setValueDb(float db) {
    m_slider->blockSignals(true);
    m_slider->setValue(int(db));
    m_slider->blockSignals(false);
    updateLabels();
}

void UserVolumeSlider::updateLabels() {
    const int v = m_slider->value();
    auto setLabel = [this](QLabel* l, const char* suffix, int delta) {
        if (delta == 0) {
            l->setText(QStringLiteral("%1dB").arg(QLatin1String(suffix)));
            l->setProperty("active", "false");
        } else {
            l->setText(QStringLiteral("%1%2dB").arg(delta > 0 ? "+" : "").arg(delta));
            l->setProperty("active", "true");
        }
        l->style()->unpolish(l);
        l->style()->polish(l);
    };
    setLabel(m_negLabel, "-", qMin(v, 0));
    setLabel(m_posLabel, "+", qMax(v, 0));
}
