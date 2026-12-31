#include "ChatDialog.h"
#include <QCloseEvent>
#include <QHBoxLayout>
#include <QPushButton>
#include <QVBoxLayout>

ChatDialog::ChatDialog(TsBackend* backend, quint64 userId, const QString& nickname,
                       QWidget* parent)
    : QDialog(parent), m_backend(backend), m_userId(userId), m_nickname(nickname) {
    setObjectName(QStringLiteral("ChatDialog"));
    setWindowTitle(QStringLiteral("私聊 - %1").arg(nickname));
    resize(380, 460);
    setAttribute(Qt::WA_StyledBackground, true);

    auto* lay = new QVBoxLayout(this);
    lay->setContentsMargins(12, 12, 12, 12);
    lay->setSpacing(8);

    m_history = new QListWidget(this);
    m_history->setObjectName(QStringLiteral("ChatHistory"));
    m_history->setSelectionMode(QAbstractItemView::NoSelection);
    m_history->setWordWrap(true);
    m_history->addActions({}); /* 只读展示 */
    lay->addWidget(m_history, 1);

    auto* row = new QWidget(this);
    auto* rowLay = new QHBoxLayout(row);
    rowLay->setContentsMargins(0, 0, 0, 0);
    rowLay->setSpacing(6);
    m_input = new QLineEdit(row);
    m_input->setObjectName(QStringLiteral("ChatInput"));
    m_input->setPlaceholderText(QStringLiteral("输入消息，Enter 发送"));
    connect(m_input, &QLineEdit::returnPressed, this, &ChatDialog::send);
    auto* sendBtn = new QPushButton(QStringLiteral("发送"), row);
    sendBtn->setObjectName(QStringLiteral("PrimaryButton"));
    connect(sendBtn, &QPushButton::clicked, this, &ChatDialog::send);
    rowLay->addWidget(m_input, 1);
    rowLay->addWidget(sendBtn);
    lay->addWidget(row);

    connect(m_backend, &TsBackend::messageReceived, this, &ChatDialog::onIncoming);
    connect(m_backend, &TsBackend::userLeft, this, &ChatDialog::onUserLeft);

    appendLine(QStringLiteral(""),
               QStringLiteral("与 %1 的私聊（消息仅双方可见）").arg(nickname), false);
}

void ChatDialog::onIncoming(quint64 senderId, const QString& text) {
    if (senderId != m_userId)
        return;
    appendLine(m_nickname, text, false);
    if (m_notifySound)
        m_notifySound(QStringLiteral("chat_message_inbound"));
}

void ChatDialog::onUserLeft(quint64 id) {
    if (id != m_userId)
        return;
    appendLine(QStringLiteral(""), QStringLiteral("—— 对方已离开服务器 ——"), false);
    m_input->setEnabled(false);
}

void ChatDialog::appendLine(const QString& who, const QString& text, bool mine) {
    auto* item = new QListWidgetItem(m_history);
    item->setData(Qt::UserRole, mine);
    item->setText(who.isEmpty() ? text : QStringLiteral("%1：%2").arg(who, text));
    item->setTextAlignment(mine ? Qt::AlignRight : Qt::AlignLeft);
    m_history->addItem(item);
    m_history->scrollToBottom();
}

void ChatDialog::send() {
    const QString text = m_input->text().trimmed();
    if (text.isEmpty())
        return;
    m_backend->sendPrivateMessage(m_userId, text);
    appendLine(QStringLiteral("我"), text, true);
    if (m_notifySound)
        m_notifySound(QStringLiteral("chat_message_outbound"));
    m_input->clear();
}

void ChatDialog::closeEvent(QCloseEvent* e) {
    emit closed(m_userId);
    QDialog::closeEvent(e);
}
