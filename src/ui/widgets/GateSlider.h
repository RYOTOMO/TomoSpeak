/* GateSlider — 音量门（Volume Gate）调节条，常驻操作面板。
 * 范围 -50..+50 dB；实时把麦克风输入电平渲染为滑条内的填充，
 * 取代原版"开始测试"按钮。拖动手柄改变门限。 */
#pragma once
#include <QWidget>

class GateSlider : public QWidget {
    Q_OBJECT
public:
    explicit GateSlider(QWidget* parent = nullptr);

    float thresholdDb() const { return m_threshold; }
    void setThresholdDb(float db);

    void setLevel(float norm); /* 0..1，映射到 -50..0 dB 的填充 */

signals:
    void thresholdChanged(float db);

protected:
    void paintEvent(QPaintEvent*) override;
    void mousePressEvent(QMouseEvent*) override;
    void mouseMoveEvent(QMouseEvent*) override;
    QSize sizeHint() const override { return {460, 64}; }
    QSize minimumSizeHint() const override { return {320, 56}; }

private:
    int dbToX(float db) const;
    float xToDb(int x) const;
    void updateFromPos(const QPoint& pos);

    float m_threshold = -30.f;
    float m_level = 0.f; /* 0..1 */
};
