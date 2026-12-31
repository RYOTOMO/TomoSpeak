#include "ChatDialog.h"
#include "ui/widgets/AvatarChip.h"
#include <QCloseEvent>
#include <QFontMetrics>
#include <QFrame>
#include <QHBoxLayout>
#include <QLabel>
#include <QStyle>
#include <QTime>
#include <QVBoxLayout>

namespace {
/* 气泡最大文本宽度（超出换行） */
constexpr int kMaxBubbleTextWidth = 250;
} // namespace

ChatDialog::ChatDialog(TsBackend* backend, quint64 userId, const QString& nickname,
                       QWidget* parent)
    : QDialog(parent), m_backend(backend), m_userId(userId), m_nickname(nickname) {
    setObjectName(QStringLiteral("ChatDialog"));
    setWindowTitle(QStringLiteral("私聊 - %1").arg(nickname));
    resize(420, 500);
    setAttribute(Qt::WA_StyledBackground, true);

    auto* lay = new QVBoxLayout(this);
    lay->setContentsMargins(12, 10, 12, 12);
    lay->setSpacing(8);

    /* 头部：头像 + 昵称 + 在线/私语状态 */
    auto* header = new QWidget(this);
    header->setObjectName(QStringLiteral("ChatHeader"));
    header->setAttribute(Qt::WA_StyledBackground, true);
    auto* headLay = new QHBoxLayout(header);
    headLay->setContentsMargins(4, 4, 4, 4);
    headLay->setSpacing(10);
    m_avatar = new AvatarChip(header);
    m_avatar->setNickname(nickname);
    m_avatar->setCursor(Qt::ArrowCursor);
    headLay->addWidget(m_avatar);
    auto* headCol = new QVBoxLayout;
    headCol->setContentsMargins(0, 0, 0, 0);
    headCol->setSpacing(1);
    m_nameLabel = new QLabel(nickname, header);
    m_nameLabel->setObjectName(QStringLiteral("ChatHeaderName"));
    m_statusLabel = new QLabel(header);
    m_statusLabel->setObjectName(QStringLiteral("ChatStatus"));
    headCol->addWidget(m_nameLabel);
    headCol->addWidget(m_statusLabel);
    headLay->addLayout(headCol, 1);
    lay->addWidget(header);

    m_history = new QListWidget(this);
    m_history->setObjectName(QStringLiteral("ChatHistory"));
    m_history->setSelectionMode(QAbstractItemView::NoSelection);
    m_history->setFrameShape(QFrame::NoFrame);
    m_history->setContextMenuPolicy(Qt::NoContextMenu);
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
    /* 在线状态/昵称/私语标记跟随用户列表与用户属性变化 */
    connect(m_backend, &TsBackend::userListUpdated, this,
            [this] { updatePresence(true); });
    connect(m_backend, &TsBackend::userUpdated, this, [this](const TsUserInfo& u) {
        if (u.id == m_userId)
            updatePresence(true);
    });

    appendSystem(QStringLiteral("与 %1 的私聊（消息仅双方可见）").arg(nickname));
    updatePresence(false);
}

void ChatDialog::onIncoming(quint64 senderId, const QString& text) {
    if (senderId != m_userId)
        return;
    appendBubble(m_nickname, text, false);
    if (m_notifySound)
        m_notifySound(QStringLiteral("chat_message_inbound"));
}

void ChatDialog::onUserLeft(quint64 id) {
    if (id != m_userId)
        return;
    updatePresence(true);
}

void ChatDialog::updatePresence(bool announceChange) {
    bool online = false;
    bool whispering = false;
    QString nickname;
    for (const auto& u : m_backend->users()) {
        if (u.id == m_userId) {
            online = true;
            whispering = u.whispering;
            nickname = u.nickname;
            break;
        }
    }
    if (!nickname.isEmpty() && nickname != m_nickname) {
        m_nickname = nickname;
        setWindowTitle(QStringLiteral("私聊 - %1").arg(nickname));
        m_nameLabel->setText(nickname);
        m_avatar->setNickname(nickname);
    }
    if (m_avatar)
        m_avatar->setWhispering(whispering);

    QString status;
    if (!online)
        status = QStringLiteral("已离开服务器");
    else if (whispering)
        status = QStringLiteral("在线 · 私语中");
    else
        status = QStringLiteral("在线");
    m_statusLabel->setText(status);
    m_statusLabel->setProperty("online", online ? "true" : "false");
    m_statusLabel->style()->unpolish(m_statusLabel);
    m_statusLabel->style()->polish(m_statusLabel);

    m_input->setEnabled(online);
    m_input->setPlaceholderText(online ? QStringLiteral("输入消息，Enter 发送")
                                       : QStringLiteral("对方不在服务器上"));

    if (announceChange) {
        if (!online && m_online)
            appendSystem(QStringLiteral("—— 对方已离开服务器 ——"));
        else if (online && !m_online)
            appendSystem(QStringLiteral("—— 对方回到了服务器 ——"));
    }
    m_online = online;
}

void ChatDialog::appendBubble(const QString& who, const QString& text, bool mine) {
    auto* holder = new QWidget(m_history);
    auto* rowLay = new QHBoxLayout(holder);
    rowLay->setContentsMargins(2, 1, 2, 1);
    rowLay->setSpacing(0);

    auto* col = new QVBoxLayout;
    col->setContentsMargins(0, 0, 0, 0);
    col->setSpacing(1);

    auto* bubble = new QLabel(text, holder);
    bubble->setObjectName(mine ? QStringLiteral("ChatBubbleMine")
                               : QStringLiteral("ChatBubbleThem"));
    bubble->setWordWrap(true);
    bubble->setTextInteractionFlags(Qt::TextSelectableByMouse);
    bubble->setTextFormat(Qt::PlainText);
    const QFontMetrics fm(bubble->font());
    /* 按文本宽度设置固定宽高（QSS 圆角 padding 也计入），避免换行被截断 */
    const QRect needed = fm.boundingRect(QRect(0, 0, kMaxBubbleTextWidth, 10000),
                                         Qt::TextWordWrap, text);
    const int width = qMin(kMaxBubbleTextWidth, needed.width() + 20);
    bubble->setFixedWidth(width);
    const int lineHeight = fm.boundingRect(QRect(0, 0, width - 20, 10000),
                                           Qt::TextWordWrap, text).height();
    bubble->setFixedHeight(lineHeight + 14);

    auto* time = new QLabel(QTime::currentTime().toString(QStringLiteral("HH:mm")), holder);
    time->setObjectName(QStringLiteral("ChatTime"));

    col->addWidget(bubble, 0, mine ? Qt::AlignRight : Qt::AlignLeft);
    col->addWidget(time, 0, mine ? Qt::AlignRight : Qt::AlignLeft);
    if (mine) {
        rowLay->addStretch(1);
        rowLay->addLayout(col);
    } else {
        rowLay->addLayout(col);
        rowLay->addStretch(1);
    }

    auto* item = new QListWidgetItem(m_history);
    item->setSizeHint(holder->sizeHint());
    m_history->addItem(item);
    m_history->setItemWidget(item, holder);
    m_history->scrollToBottom();
}

void ChatDialog::appendSystem(const QString& text) {
    auto* holder = new QWidget(m_history);
    auto* rowLay = new QHBoxLayout(holder);
    rowLay->setContentsMargins(2, 1, 2, 1);
    auto* label = new QLabel(text, holder);
    label->setObjectName(QStringLiteral("ChatSystem"));
    label->setWordWrap(true);
    label->setAlignment(Qt::AlignCenter);
    rowLay->addWidget(label, 1);
    auto* item = new QListWidgetItem(m_history);
    item->setSizeHint(holder->sizeHint());
    m_history->addItem(item);
    m_history->setItemWidget(item, holder);
    m_history->scrollToBottom();
}

void ChatDialog::send() {
    const QString text = m_input->text().trimmed();
    if (text.isEmpty())
        return;
    m_backend->sendPrivateMessage(m_userId, text);
    appendBubble(QStringLiteral("我"), text, true);
    if (m_notifySound)
        m_notifySound(QStringLiteral("chat_message_outbound"));
    m_input->clear();
}

void ChatDialog::closeEvent(QCloseEvent* e) {
    emit closed(m_userId);
    QDialog::closeEvent(e);
}
