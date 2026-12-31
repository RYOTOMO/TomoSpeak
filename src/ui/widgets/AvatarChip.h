/* AvatarChip — 圆形头像按钮。
 * 无头像时显示 nickname 首字母，背景色由 nickname 哈希决定（同人同色），
 * 说话时外圈高亮。 */
#pragma once
#include <QPushButton>

class AvatarChip : public QPushButton {
    Q_OBJECT
public:
    explicit AvatarChip(QWidget* parent = nullptr);

    void setNickname(const QString& nickname);
    QString nickname() const { return m_nickname; }

    void setTalking(bool talking);
    bool talking() const { return m_talking; }

    void setWhispering(bool whispering);
    bool whispering() const { return m_whispering; }

    /* 根据昵称计算稳定的头像背景色 */
    static QColor colorForNickname(const QString& nickname);

protected:
    void paintEvent(QPaintEvent*) override;
    QSize sizeHint() const override { return {36, 36}; }

private:
    void refresh();

    void updateToolTip();

    QString m_nickname;
    bool m_talking = false;
    bool m_whispering = false;
};
