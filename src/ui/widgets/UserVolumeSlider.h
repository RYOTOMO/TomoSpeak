/* UserVolumeSlider — 每个用户行里的本地音量调节条。
 * 两端固定有 "-dB" 和 "+dB" 标签；拖动后在实际改变的那一侧补上具体数值
 * （如 "-5dB"），回到 0 时数值隐藏。范围 ±30dB，默认居中。 */
#pragma once
#include <QWidget>
#include <QSlider>
#include <QLabel>

class UserVolumeSlider : public QWidget {
    Q_OBJECT
public:
    explicit UserVolumeSlider(QWidget* parent = nullptr);

    void setUserId(quint64 id) { m_userId = id; }
    float valueDb() const { return float(m_slider->value()); }
    void setValueDb(float db);

signals:
    void volumeChanged(quint64 userId, float db);

private:
    void updateLabels();

    quint64 m_userId = 0;
    QSlider* m_slider = nullptr;
    QLabel* m_negLabel = nullptr;
    QLabel* m_posLabel = nullptr;
};
