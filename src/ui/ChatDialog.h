/* ChatDialog — 私聊窗口（频道文字聊天已弃用，仅保留一对一私聊）。
 * 每个对话一个非模态窗口：发送走 TsBackend::sendPrivateMessage，
 * 接收来自 TsBackend::messageReceived（senderId 匹配时追加）。
 * 头部显示头像/在线状态/私语标记，消息为带时间戳的气泡。 */
#pragma once
#include "bridge/TsBackend.h"
#include <QDialog>
#include <QLineEdit>
#include <QListWidget>
#include <functional>

class AvatarChip;
class QLabel;

class ChatDialog : public QDialog {
    Q_OBJECT
public:
    ChatDialog(TsBackend* backend, quint64 userId, const QString& nickname,
               QWidget* parent = nullptr);
    /* 通知音效回调（由 MainWindow 注入，播放 chat_message_* 事件） */
    void setNotifySound(std::function<void(const QString&)> fn) { m_notifySound = std::move(fn); }

    quint64 userId() const { return m_userId; }

public slots:
    /* 对方消息到达（senderId 不匹配时忽略） */
    void onIncoming(quint64 senderId, const QString& text);
    /* 对方离开服务器：禁用输入并提示 */
    void onUserLeft(quint64 id);

signals:
    void closed(quint64 userId);

protected:
    void closeEvent(QCloseEvent* e) override;

private:
    void appendBubble(const QString& who, const QString& text, bool mine);
    void appendSystem(const QString& text);
    void updatePresence(bool announceChange);
    void send();

    TsBackend* m_backend = nullptr;
    quint64 m_userId = 0;
    QString m_nickname;
    QListWidget* m_history = nullptr;
    QLineEdit* m_input = nullptr;
    AvatarChip* m_avatar = nullptr;
    QLabel* m_nameLabel = nullptr;
    QLabel* m_statusLabel = nullptr;
    bool m_online = false;
    std::function<void(const QString&)> m_notifySound;
};
