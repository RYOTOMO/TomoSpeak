#include "MainWindow.h"
#include "ui/Theme.h"
#include "ui/ChatDialog.h"
#include "ui/widgets/FlowLayout.h"
#include "ui/widgets/AvatarChip.h"
#include "ui/widgets/UserVolumeSlider.h"
#ifdef TOMOSPEAK_WITH_CORE
#include "bridge/FfiBackend.h"
#endif
#include <QApplication>
#include <QCloseEvent>
#include <QDialogButtonBox>
#include <QEvent>
#include <QEventLoop>
#include <QFile>
#include <QFileDialog>
#include <QFormLayout>
#include <QInputDialog>
#include <QKeyEvent>
#include <QKeySequenceEdit>
#include <QShortcut>
#include <QGridLayout>
#include <QHBoxLayout>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QMenu>
#include <QMessageBox>
#include <QButtonGroup>
#include <QPainter>
#include <QPolygon>
#include <QPushButton>
#include <QRadioButton>
#include <QResizeEvent>
#include <QScrollBar>
#include <QStackedWidget>
#include <QStyle>
#include <QTimer>
#include <QVBoxLayout>
#include <algorithm>
#include <cmath>
#include <functional>

namespace {

void repolish(QWidget* w) {
    w->style()->unpolish(w);
    w->style()->polish(w);
}

/* 简易图标绘制（qt6-svg 未安装，用 QPainter 自绘） */
QIcon makeIcon(std::function<void(QPainter&, const QRect&, const QColor&)> paint,
               const QColor& color, bool slashed = false) {
    QPixmap pm(36, 36);
    pm.fill(Qt::transparent);
    QPainter p(&pm);
    p.setRenderHint(QPainter::Antialiasing);
    paint(p, QRect(6, 6, 24, 24), color);
    if (slashed) {
        QPen pen(QColor(210, 15, 57), 3);
        p.setPen(pen);
        p.drawLine(4, 32, 32, 4);
    }
    return QIcon(pm);
}

QIcon micIcon(bool muted, bool checked) {
    const QColor c = Theme::instance().color(checked ? QStringLiteral("base")
                                                     : QStringLiteral("subtext0"));
    auto paint = [](QPainter& p, const QRect& r, const QColor& c) {
        const int cx = r.center().x();
        const int capTop = r.top() + 1;
        const int capH = r.height() * 0.42;
        /* 拾音胶囊 */
        p.setPen(Qt::NoPen);
        p.setBrush(c);
        p.drawRoundedRect(QRect(cx - 4, capTop, 8, capH), 4, 4);
        /* U 型支架 + 引线 + 底座 */
        p.setPen(QPen(c, 2.2, Qt::SolidLine, Qt::RoundCap));
        p.setBrush(Qt::NoBrush);
        const int arcBottom = capTop + capH + 8;
        p.drawArc(QRect(cx - 8, capTop + capH - 4, 16, 12), 180 * 16, 180 * 16);
        p.drawLine(QPoint(cx, arcBottom), QPoint(cx, r.bottom() - 4));
        p.drawLine(QPoint(cx - 6, r.bottom() - 3), QPoint(cx + 6, r.bottom() - 3));
    };
    return makeIcon(paint, c, muted);
}

/* 齿轮图标：设置入口 */
QIcon gearIcon() {
    auto paint = [](QPainter& p, const QRect& r, const QColor& c) {
        const QPointF center = r.center();
        const double radius = r.width() / 2.0;
        QPen pen(c, 3.2, Qt::SolidLine, Qt::RoundCap);
        p.setPen(pen);
        for (int i = 0; i < 8; ++i) {
            const double a = i * M_PI / 4.0;
            p.drawLine(center + QPointF(std::cos(a) * radius * 0.55, std::sin(a) * radius * 0.55),
                       center + QPointF(std::cos(a) * radius * 0.82, std::sin(a) * radius * 0.82));
        }
        p.setPen(Qt::NoPen);
        p.setBrush(c);
        p.drawEllipse(center, radius * 0.52, radius * 0.52);
        p.setCompositionMode(QPainter::CompositionMode_Clear);
        p.drawEllipse(center, radius * 0.2, radius * 0.2);
    };
    return makeIcon(paint, QColor(108, 111, 133));
}

QIcon speakerIcon(bool muted, bool checked) {
    const QColor c = Theme::instance().color(checked ? QStringLiteral("base")
                                                     : QStringLiteral("subtext0"));
    auto paint = [muted](QPainter& p, const QRect& r, const QColor& c) {
        const int w = r.width(), h = r.height();
        const int cy = r.center().y();
        /* 喇叭锥体 */
        QPolygonF cone;
        cone << QPointF(r.left() + 2, cy - h * 0.14)
             << QPointF(r.left() + w * 0.30, cy - h * 0.14)
             << QPointF(r.left() + w * 0.50, r.top() + 1)
             << QPointF(r.left() + w * 0.50, r.bottom() - 1)
             << QPointF(r.left() + w * 0.30, cy + h * 0.14)
             << QPointF(r.left() + 2, cy + h * 0.14);
        p.setPen(QPen(c, 1.6, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.setBrush(c);
        p.drawPolygon(cone);
        p.setPen(QPen(c, 2.2, Qt::SolidLine, Qt::RoundCap));
        p.setBrush(Qt::NoBrush);
        if (muted) {
            const QColor danger(210, 15, 57);
            p.setPen(QPen(danger, 2.6, Qt::SolidLine, Qt::RoundCap));
            p.drawLine(QPointF(r.left() + w * 0.58, cy - 5), QPointF(r.right() - 2, cy + 5));
            p.drawLine(QPointF(r.left() + w * 0.58, cy + 5), QPointF(r.right() - 2, cy - 5));
        } else {
            /* 两道声波弧 */
            p.drawArc(QRect(r.left() + w * 0.56, cy - 6, 11, 12), -55 * 16, 110 * 16);
            p.drawArc(QRect(r.left() + w * 0.56 - 3, cy - 11, 17, 22), -50 * 16, 100 * 16);
        }
    };
    return makeIcon(paint, c);
}

/* 精细图标来自 Adwaita 主题预渲染 PNG（assets/icons/，两主题×常态/静音），
 * 找不到文件时回退到上面的手绘版本 */
QIcon assetIcon(const QString& fileName) {
    QString dir = QDir(QCoreApplication::applicationDirPath())
                      .absoluteFilePath(QStringLiteral("assets/icons"));
    if (!QFile::exists(dir + QLatin1Char('/') + fileName))
        dir = QStringLiteral(TOMOSPEAK_SOURCE_DIR "/assets/icons");
    const QString path = dir + QLatin1Char('/') + fileName;
    return QFile::exists(path) ? QIcon(path) : QIcon();
}

/* 可自定义快捷键清单：id 用于 QSettings 键（shortcuts/<id>），seq 为默认组合 */
struct ShortcutSpec {
    const char* id;
    const char* label;
    const char* seq;
};
const ShortcutSpec kShortcutSpecs[] = {
    {"disconnect", "断开连接（退出服务器）", "Ctrl+D"},
    {"mic_mute", "麦克风静音开关", "Ctrl+M"},
    {"spk_mute", "扬声器静音开关", "Ctrl+Shift+M"},
    {"sidebar", "折叠 / 展开侧栏", "Ctrl+B"},
    {"settings", "打开设置", "Ctrl+,"},
    {"ptt", "按键说话（按住期间发送）", "F8"},
};

QKeyCombination firstKey(const QKeySequence& seq) {
    return seq.isEmpty() ? QKeyCombination(Qt::Key_unknown) : seq[0];
}

} // namespace

MainWindow::MainWindow(QWidget* parent)
    : QMainWindow(parent), m_settings(QSettings::NativeFormat, QSettings::UserScope,
                                      QStringLiteral("tomospeak"),
                                      QStringLiteral("tomospeak")) {
    setWindowTitle(QStringLiteral("Tomospeak"));
    resize(1080, 720);
    setMinimumSize(520, 420);
    setObjectName(QStringLiteral("TomospeakWindow"));

    loadShortcuts();

#ifdef TOMOSPEAK_WITH_CORE
    /* 默认 FfiBackend；TOMOSPEAK_BACKEND=mock 时强制假数据 */
    if (qEnvironmentVariable("TOMOSPEAK_BACKEND") != QStringLiteral("mock"))
        m_backend = new FfiBackend(this);
    else
        m_backend = new MockBackend(this);
#else
    m_backend = new MockBackend(this);
#endif

    auto* central = new QWidget(this);
    central->setObjectName(QStringLiteral("CentralArea"));
    auto* rootLay = new QHBoxLayout(central);
    rootLay->setContentsMargins(0, 0, 0, 0);
    rootLay->setSpacing(0);

    buildSidebar();
    buildTopBar();
    buildChannelArea();
    buildAudioPanel();
    buildIdentityArea();

    loadSettings();

    rootLay->addWidget(m_sidebar);

    auto* rightCol = new QWidget(this);
    auto* rightLay = new QVBoxLayout(rightCol);
    rightLay->setContentsMargins(14, 10, 14, 10);
    rightLay->setSpacing(10);

    auto* topBar = new QWidget(rightCol);
    topBar->setObjectName(QStringLiteral("TopBar"));
    auto* topLay = new QHBoxLayout(topBar);
    topLay->setContentsMargins(0, 0, 0, 0);
    topLay->setSpacing(10);
    topLay->addWidget(m_serverNameBtn);
    topLay->addWidget(m_addressInput, 1);
    topLay->addWidget(m_connectBtn);
    rightLay->addWidget(topBar);

    rightLay->addWidget(m_channelScroll);

    auto* audioPanel = new QWidget(rightCol);
    audioPanel->setObjectName(QStringLiteral("AudioPanel"));
    audioPanel->setAttribute(Qt::WA_StyledBackground, true);
    rightLay->addWidget(audioPanel, 1);

    auto* audioLay = new QVBoxLayout(audioPanel);
    audioLay->setContentsMargins(12, 10, 12, 10);
    audioLay->setSpacing(8);

    auto* devRow = new QHBoxLayout;
    devRow->setSpacing(8);
    auto* inLbl = new QLabel(QStringLiteral("输入设备"), audioPanel);
    auto* outLbl = new QLabel(QStringLiteral("输出设备"), audioPanel);
    m_panelInDev->setMinimumWidth(160);
    m_panelOutDev->setMinimumWidth(160);
    devRow->addWidget(inLbl);
    devRow->addWidget(m_panelInDev, 1);
    devRow->addSpacing(16);
    devRow->addWidget(outLbl);
    devRow->addWidget(m_panelOutDev, 1);
    audioLay->addLayout(devRow);

    audioLay->addWidget(m_gate);

    auto* dspGrid = new QGridLayout;
    dspGrid->setHorizontalSpacing(24);
    dspGrid->setVerticalSpacing(4);
    dspGrid->addWidget(m_dspKeyboard, 0, 0);
    dspGrid->addWidget(m_dspEchoCancel, 0, 1);
    dspGrid->addWidget(m_dspNoise, 1, 0);
    dspGrid->addWidget(m_dspDuck, 1, 1);
    audioLay->addLayout(dspGrid);

    auto* duckRow = new QHBoxLayout;
    duckRow->setSpacing(8);
    auto* duckLabel = new QLabel(QStringLiteral("我说话时降低其他用户音量"), audioPanel);
    duckLabel->setObjectName(QStringLiteral("DuckLabel"));
    duckRow->addWidget(duckLabel);
    duckRow->addWidget(m_duckAmount, 1);
    duckRow->addWidget(m_duckSpin);
    audioLay->addLayout(duckRow);

    auto* pttRow = new QHBoxLayout;
    pttRow->setSpacing(10);
    pttRow->addWidget(m_pttBtn);
    m_whisperBtn = new QPushButton(QStringLiteral("私语…"), audioPanel);
    m_whisperBtn->setObjectName(QStringLiteral("WhisperButton"));
    m_whisperBtn->setCursor(Qt::PointingHandCursor);
    m_whisperBtn->setToolTip(QStringLiteral("选择私语目标（定向语音）"));
    connect(m_whisperBtn, &QPushButton::clicked, this, &MainWindow::showWhisperDialog);
    pttRow->addWidget(m_whisperBtn);
    pttRow->addStretch(1);
    audioLay->addLayout(pttRow);
    audioLay->addStretch(1);

    auto* bottomRow = new QHBoxLayout;
    bottomRow->addStretch(1);
    bottomRow->addWidget(m_awayBtn);
    bottomRow->addWidget(m_contactsBtn);
    bottomRow->addWidget(m_identityBtn);
    rightLay->addLayout(bottomRow);

    rootLay->addWidget(rightCol, 1);
    setCentralWidget(central);
    applyShortcuts();

    /* 信号连接 */
    connect(m_backend, &TsBackend::connected, this, &MainWindow::onConnected);
    connect(m_backend, &TsBackend::connectFailed, this, &MainWindow::onConnectFailed);
    connect(m_backend, &TsBackend::disconnected, this, &MainWindow::onDisconnected);
    connect(m_backend, &TsBackend::channelListUpdated, this, &MainWindow::rebuildChannels);
    connect(m_backend, &TsBackend::userListUpdated, this, &MainWindow::rebuildUsers);
    connect(m_backend, &TsBackend::userUpdated, this, &MainWindow::rebuildUsers);
    connect(m_backend, &TsBackend::userLeft, this, &MainWindow::rebuildUsers);
    /* 自己所在频道可能随用户列表/自身属性更新而变化，同步频道选中态 */
    connect(m_backend, &TsBackend::userListUpdated, this, &MainWindow::rebuildChannels);
    connect(m_backend, &TsBackend::userUpdated, this, &MainWindow::rebuildChannels);
    connect(m_backend, &TsBackend::pokeReceived, this, [this](quint64 sender, const QString& text) {
        Q_UNUSED(sender);
        playSound(QStringLiteral("you_were_poked"));
        toast(text);
    });
    /* 私聊：窗口开着就进窗口（ChatDialog 自己连），没开就 toast 预览 */
    connect(m_backend, &TsBackend::messageReceived, this, [this](quint64 senderId, const QString& text) {
        if (m_chats.contains(senderId) && m_chats.value(senderId))
            return;
        playSound(QStringLiteral("chat_message_inbound"));
        QString nick = QStringLiteral("用户 %1").arg(senderId);
        for (const auto& u : m_backend->users())
            if (u.id == senderId)
                nick = u.nickname;
        toast(QStringLiteral("私聊 %1：%2").arg(nick, text.left(40)));
    });
    connect(m_backend, &TsBackend::micLevel, m_gate, &GateSlider::setLevel);
    connect(m_backend, &TsBackend::errorOccurred, this, [this](const QString& t) { toast(t); });
    connect(m_backend, &TsBackend::userListUpdated, this, [this] {
        pruneWhisperTargets();
        updateWhisperUi();
    });
    connect(m_backend, &TsBackend::userUpdated, this, [this] {
        pruneWhisperTargets();
        updateWhisperUi();
    });
    connect(m_backend, &TsBackend::channelListUpdated, this, [this] {
        pruneWhisperTargets();
        updateWhisperUi();
    });

    /* 通知音效：内置音效包（assets/sounds），核心创建后立刻设置目录与音量 */
    const bool soundEnabled = m_settings.value(QStringLiteral("sounds/enabled"), true).toBool();
    m_backend->setNotificationDir(soundEnabled ? effectiveSoundDir() : QString());
    const int notifyVol = qBound(0, m_settings.value(QStringLiteral("sounds/volume"), 80).toInt(), 100);
    m_backend->setNotificationVolume(notifyVol / 100.0f);

    rebuildChannels();
    rebuildUsers();
    m_sideStack->setCurrentIndex(1); /* 默认展开态显示用户列表 */
    if (QCoreApplication::arguments().contains(QStringLiteral("--collapsed")))
        toggleSidebar();

    /* 开发辅助：TOMOSPEAK_DEV_SHOW=whisper|chat|settings 启动后直接打开对应
     * 弹窗，用于离屏截图检查（不影响正常使用）。 */
    const QString devShow = qEnvironmentVariable("TOMOSPEAK_DEV_SHOW");
    if (!devShow.isEmpty()) {
        QTimer::singleShot(600, this, [this, devShow] {
            if (devShow == QStringLiteral("whisper")) {
                showWhisperDialog();
            } else if (devShow == QStringLiteral("settings")) {
                buildSettingsDialog();
                m_settingsDialog->show();
            } else if (devShow == QStringLiteral("chat")) {
                const auto& users = m_backend->users();
                const quint64 self = m_backend->selfId();
                for (const auto& u : users) {
                    if (u.id != self) {
                        openChat(u.id);
                        /* Mock 后端注入一条示例消息，验证气泡布局 */
                        if (auto* mock = qobject_cast<MockBackend*>(m_backend))
                            QTimer::singleShot(100, mock, [mock, u] {
                                mock->simulateIncomingMessage(
                                    u.id, QStringLiteral("这是一条用于检查气泡换行样式的示例消息，"
                                                         "稍微长一点看看自动换行效果。"));
                            });
                        break;
                    }
                }
            }
        });
    }

    /* 联调用：环境变量直连（不经过地址输入框，不写入历史或设置） */
    const QString envAddr = qEnvironmentVariable("TOMOSPEAK_AUTOCONNECT_ADDR");
    if (!envAddr.isEmpty() && m_backend) {
        const QString nick = qEnvironmentVariable("TOMOSPEAK_AUTOCONNECT_NICK", m_nickEdit->text());
        const QString pw = qEnvironmentVariable("TOMOSPEAK_AUTOCONNECT_PASSWORD");
        QTimer::singleShot(300, this, [this, envAddr, nick, pw] {
            m_backend->connectToServer(envAddr, nick, pw);
        });
    }

    /* 默认服务器自动连接 */
    const int di = defaultIndex();
    if (di >= 0 && !m_history[di].address.isEmpty() &&
        m_settings.value(QStringLiteral("behavior/autoConnect"), true).toBool()) {
        const QString addr = m_history[di].address;
        const QString pw = m_history[di].password;
        QTimer::singleShot(300, this, [this, addr, pw] {
            m_backend->connectToServer(addr, m_nickEdit->text(), pw);
        });
    }
}

/* 内置音效包（assets/sounds，视构建分支可能存在或不存在）；设置里指向了有效自定义目录时优先使用 */
QString MainWindow::effectiveSoundDir() {
    const QString dir = m_settings.value(QStringLiteral("sounds/dir")).toString();
    if (!dir.isEmpty() && QFile::exists(dir + QStringLiteral("/connected.wav")))
        return dir;
    QString bundled = QDir(QCoreApplication::applicationDirPath())
                          .absoluteFilePath(QStringLiteral("assets/sounds"));
    if (!QFile::exists(bundled + QStringLiteral("/connected.wav")))
        bundled = QStringLiteral(TOMOSPEAK_SOURCE_DIR "/assets/sounds");
    return QFile::exists(bundled + QStringLiteral("/connected.wav")) ? bundled : QString();
}

void MainWindow::loadSettings() {
    /* 记忆窗口几何（大小/位置/最大化），无效则用默认尺寸 */
    const QByteArray geo = m_settings.value(QStringLiteral("ui/geometry")).toByteArray();
    if (geo.isEmpty() || !restoreGeometry(geo))
        resize(1080, 720);
    const QString lastAddr = m_settings.value(QStringLiteral("last/address")).toString();
    const QString nick = m_settings.value(QStringLiteral("identity/nickname"), QStringLiteral("Arch")).toString();
    m_nickEdit->setText(nick);

    const QJsonDocument doc = QJsonDocument::fromJson(
        m_settings.value(QStringLiteral("servers/history")).toString().toUtf8());
    for (const auto& v : doc.array()) {
        const QJsonObject o = v.toObject();
        ServerEntry e;
        e.address = o.value(QStringLiteral("address")).toString();
        if (e.address.isEmpty())
            continue; /* 过滤空地址脏数据 */
        e.password = o.value(QStringLiteral("password")).toString();
        e.serverName = o.value(QStringLiteral("serverName")).toString();
        e.isDefault = o.value(QStringLiteral("isDefault")).toBool();
        m_history << e;
    }
    m_addressInput->setText(lastAddr);
}

void MainWindow::saveHistory() {
    QJsonArray arr;
    for (const auto& e : m_history) {
        QJsonObject o;
        o.insert(QStringLiteral("address"), e.address);
        o.insert(QStringLiteral("password"), e.password);
        o.insert(QStringLiteral("serverName"), e.serverName);
        o.insert(QStringLiteral("isDefault"), e.isDefault);
        arr << o;
    }
    m_settings.setValue(QStringLiteral("servers/history"),
                        QString::fromUtf8(QJsonDocument(arr).toJson(QJsonDocument::Compact)));
}

int MainWindow::defaultIndex() const {
    for (int i = 0; i < m_history.size(); ++i)
        if (m_history[i].isDefault)
            return i;
    return -1;
}

void MainWindow::setDefaultServer(int index) {
    for (int i = 0; i < m_history.size(); ++i)
        m_history[i].isDefault = (i == index);
    saveHistory();
    m_serverNameBtn->setProperty("isDefault", index >= 0 ? "true" : "false");
    repolish(m_serverNameBtn);
    toast(index >= 0 ? QStringLiteral("已将 %1 设为默认服务器，启动时自动连接")
                           .arg(m_history[index].serverName)
                     : QStringLiteral("已取消默认服务器"));
}

void MainWindow::rememberConnected(const QString& address) {
    if (address.isEmpty())
        return; /* 空地址不入历史 */
    for (int i = 0; i < m_history.size(); ++i) {
        if (m_history[i].address == address)
            return; /* 已存在，不重复记录 */
    }
    ServerEntry e;
    e.address = address;
    m_history.prepend(e);
    saveHistory();
}

/* ---------------- 顶栏 ---------------- */

void MainWindow::buildTopBar() {
    m_serverNameBtn = new QPushButton(this);
    m_serverNameBtn->setObjectName(QStringLiteral("ServerNameButton"));
    m_serverNameBtn->setProperty("isDefault", "false");
    m_serverNameBtn->setToolTip(QStringLiteral("点击设为默认服务器（启动自动连接）"));
    m_serverNameBtn->setVisible(false);
    connect(m_serverNameBtn, &QPushButton::clicked, this, [this] {
        const QString addr = m_addressInput->text().trimmed();
        for (int i = 0; i < m_history.size(); ++i) {
            if (m_history[i].address == addr) {
                setDefaultServer(m_history[i].isDefault ? -1 : i);
                return;
            }
        }
        /* 首次连接成功后还没来得及写入历史 */
        ServerEntry e;
        e.address = addr;
        e.serverName = m_backend->serverName();
        m_history.prepend(e);
        saveHistory();
        setDefaultServer(0);
    });

    m_addressInput = new QLineEdit(this);
    m_addressInput->setObjectName(QStringLiteral("AddressInput"));
    m_addressInput->setPlaceholderText(QStringLiteral("输入服务器地址，如 ts.example.com:9987"));
    m_addressInput->setClearButtonEnabled(true);
    /* 空地址框点击/聚焦时自动弹出连接历史（常见登录框行为） */
    m_addressInput->installEventFilter(this);
    connect(m_addressInput, &QLineEdit::returnPressed, this, &MainWindow::onConnectClicked);

    m_connectBtn = new QPushButton(this);
    m_connectBtn->setObjectName(QStringLiteral("ConnectButton"));
    m_connectBtn->setProperty("variant", "primary");
    m_connectBtn->setIconSize(QSize(22, 22));
    refreshConnectButton();
    connect(m_connectBtn, &QPushButton::clicked, this, &MainWindow::onConnectClicked);
}

/* 连接/断开按钮：纯图标（Adwaita 勾=连接，叉=断开），悬停提示兜底 */
void MainWindow::refreshConnectButton() {
    if (!m_connectBtn)
        return;
    const bool connected = m_backend && m_backend->isConnected();
    m_connectBtn->setText(QString());
    const QString discKey =
        shortcutSeq(QStringLiteral("disconnect")).toString(QKeySequence::NativeText);
    m_connectBtn->setToolTip(connected
                                 ? (discKey.isEmpty()
                                        ? QStringLiteral("断开连接")
                                        : QStringLiteral("断开连接 (%1)").arg(discKey))
                                 : QStringLiteral("连接服务器"));
    const QString theme = Theme::instance().current() == QStringLiteral("dark")
                              ? QStringLiteral("dark")
                              : QStringLiteral("light");
    const QIcon icon = assetIcon(connected
                                     ? QStringLiteral("connect-x-%1.png").arg(theme)
                                     : QStringLiteral("connect-check-%1.png").arg(theme));
    m_connectBtn->setIcon(icon);
}

void MainWindow::onConnectClicked() {
    if (m_backend->isConnected()) {
        m_backend->disconnect();
        return;
    }
    const QString addr = m_addressInput->text().trimmed();
    if (addr.isEmpty()) {
        showHistoryPopup();
        return;
    }
    /* 查历史，取该服务器记忆的密码 */
    QString password;
    for (const auto& e : m_history)
        if (e.address == addr)
            password = e.password;
    m_backend->connectToServer(addr, m_nickEdit->text(), password);
}

void MainWindow::showHistoryPopup() {
    if (m_history.isEmpty() || m_historyPop)
        return;
    auto* pop = new QDialog(this, Qt::Popup | Qt::FramelessWindowHint);
    pop->setObjectName(QStringLiteral("HistoryPopup"));
    /* 列表自己有圆角，弹窗本体必须透明，否则四角会露出方形的默认底色 */
    pop->setAttribute(Qt::WA_TranslucentBackground);
    pop->setAttribute(Qt::WA_DeleteOnClose);
    m_historyPop = pop;
    auto* lay = new QVBoxLayout(pop);
    lay->setContentsMargins(6, 6, 6, 6);
    auto* list = new QListWidget(pop);
    list->setObjectName(QStringLiteral("HistoryList"));
    for (const auto& e : m_history)
        list->addItem(e.serverName.isEmpty() ? e.address
                                             : QStringLiteral("%1  ·  %2").arg(e.serverName, e.address));
    list->setFixedHeight(qMin(list->count(), 4) * 36 + 8); /* 最多显示 4 条 */
    lay->addWidget(list);
    pop->move(m_addressInput->mapToGlobal(QPoint(0, m_addressInput->height() + 4)));
    pop->setFixedWidth(m_addressInput->width());
    connect(list, &QListWidget::itemClicked, this, [this, pop, list](QListWidgetItem* it) {
        const int row = list->row(it);
        m_addressInput->setText(m_history[row].address);
        pop->accept();
        onConnectClicked(); /* 选中即连接，密码从历史带出 */
    });
    pop->exec();
}

void MainWindow::onConnected(const QString& serverName) {
    refreshConnectButton();
    m_serverNameBtn->setText(serverName);
    m_serverNameBtn->setVisible(true);
    m_suppressPresenceSounds = false;
    rememberConnected(m_addressInput->text().trimmed());
    /* 连接建立后第一个用户列表只填充集合，不播进/出音效 */
    m_channelUsersSeeded = false;
    /* 更新历史里的服务器名 */
    const QString addr = m_addressInput->text().trimmed();
    for (auto& e : m_history)
        if (e.address == addr && e.serverName.isEmpty())
            e.serverName = serverName;
    saveHistory();
    m_settings.setValue(QStringLiteral("last/address"), addr);
    m_serverNameBtn->setProperty("isDefault", defaultIndex() >= 0 &&
                                                  m_history[defaultIndex()].address == addr
                                              ? "true"
                                              : "false");
    repolish(m_serverNameBtn);
    playSound(QStringLiteral("connected"));
}

void MainWindow::onConnectFailed(const QString& reason) {
    refreshConnectButton();
    playSound(QStringLiteral("error"));
    toast(QStringLiteral("连接失败：%1").arg(reason));
}

void MainWindow::onDisconnected(const QString& reason) {
    playSound(reason.contains(QStringLiteral("closed by server"))
                  ? QStringLiteral("connection_lost")
                  : QStringLiteral("disconnected"));
    m_serverNameBtn->setVisible(false);
    refreshConnectButton();
    /* 断开期间不播进/出频道音效，只保留 connection_lost/disconnected */
    m_suppressPresenceSounds = true;
    m_channelUsersSeeded = false;
    /* 断开后清空瞬态状态：私语目标、私聊窗口、频道展开、进出频道通知差分 */
    clearWhisperTargets();
    const QList<QPointer<ChatDialog>> chats = m_chats.values();
    for (const auto& dlg : chats)
        if (dlg)
            dlg->close();
    m_chats.clear();
    m_lastChannelUsers.clear();
    m_channelUsersSeeded = false;
    m_expandedChannel = 0;
    rebuildChannels();
}

/* ---------------- 频道区 ---------------- */

void MainWindow::buildChannelArea() {
    m_channelScroll = new QScrollArea(this);
    m_channelScroll->setObjectName(QStringLiteral("ChannelArea"));
    m_channelScroll->setWidgetResizable(true);
    m_channelScroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    m_channelScroll->setFixedHeight(108); /* 预留两行，多了滚动 */

    m_channelInner = new QWidget;
    m_channelInner->setAttribute(Qt::WA_StyledBackground, true);
    m_channelLay = new QVBoxLayout(m_channelInner);
    m_channelLay->setContentsMargins(4, 4, 4, 4);
    m_channelLay->setSpacing(6);

    auto* row0 = new QWidget(m_channelInner);
    auto* row0Lay = new QHBoxLayout(row0);
    row0Lay->setContentsMargins(0, 0, 0, 0);
    m_channelRowLayouts << new FlowLayout(nullptr, 0, 6);
    row0Lay->addLayout(m_channelRowLayouts[0], 1);
    row0Lay->addStretch(0);
    m_channelLay->addWidget(row0);

    auto* row1 = new QWidget(m_channelInner);
    auto* row1Lay = new QHBoxLayout(row1);
    row1Lay->setContentsMargins(0, 0, 0, 0);
    m_childBreadcrumb = new QLabel(row1);
    m_childBreadcrumb->setObjectName(QStringLiteral("ChildBreadcrumb"));
    m_childBreadcrumb->setVisible(false);
    row1Lay->addWidget(m_childBreadcrumb);
    auto* childFlow = new FlowLayout(nullptr, 0, 6);
    m_channelRowLayouts << childFlow;
    row1Lay->addLayout(childFlow, 1);
    row1Lay->addStretch(0);
    m_channelLay->addWidget(row1);

    m_channelLay->addStretch(1);
    m_channelScroll->setWidget(m_channelInner);
}

QPushButton* MainWindow::makeChannelChip(const TsChannelInfo& c) {
    auto* chip = new QPushButton(c.name, m_channelInner);
    chip->setObjectName(QStringLiteral("ChannelChip"));
    chip->setCheckable(true);
    chip->setCursor(Qt::PointingHandCursor);
    chip->setToolTip(c.hasPassword ? QStringLiteral("需要密码") : c.name);
    chip->setChecked(c.id == m_backend->currentChannel());
    connect(chip, &QPushButton::clicked, this, [this, c] {
        if (c.id != m_backend->currentChannel()) {
            QString password;
            if (c.hasPassword) {
                bool ok = false;
                password = QInputDialog::getText(this, QStringLiteral("需要密码"),
                                                 QStringLiteral("频道「%1」的密码：").arg(c.name),
                                                 QLineEdit::Password, QString(), &ok);
                if (!ok)
                    return;
            }
            m_backend->enterChannel(c.id, password);
        }
        playSound(QStringLiteral("channel_switched"));
        /* 有子频道就展开到第二行 */
        bool hasChildren = false;
        for (const auto& ch : m_backend->channels())
            if (ch.parentId == c.id)
                hasChildren = true;
        m_expandedChannel = hasChildren ? c.id : 0;
        rebuildChannels();
    });
    chip->setContextMenuPolicy(Qt::CustomContextMenu);
    connect(chip, &QPushButton::customContextMenuRequested, chip,
            [this, c, chip](const QPoint& pos) {
                showChannelContextMenu(chip, c, chip->mapToGlobal(pos));
            });
    return chip;
}

void MainWindow::rebuildChannels() {
    /* 清空两行 */
    for (auto* lay : m_channelRowLayouts) {
        while (QLayoutItem* it = lay->takeAt(0)) {
            if (QWidget* w = it->widget())
                w->deleteLater();
            delete it;
        }
    }
    const auto& chans = m_backend->channels();
    for (const auto& c : chans) {
        if (c.parentId == 0)
            m_channelRowLayouts[0]->addWidget(makeChannelChip(c));
    }
    if (m_expandedChannel) {
        int children = 0;
        QString parentName;
        bool parentExists = false;
        for (const auto& c : chans) {
            if (c.parentId == m_expandedChannel) {
                m_channelRowLayouts[1]->addWidget(makeChannelChip(c));
                children++;
            }
            if (c.id == m_expandedChannel) {
                parentExists = true;
                parentName = c.name;
            }
        }
        if (!parentExists)
            m_expandedChannel = 0; /* 展开的频道已被删除 */
        m_childBreadcrumb->setVisible(children > 0 && parentExists);
        m_childBreadcrumb->setText(QStringLiteral("%1 › 子频道").arg(parentName));
    } else {
        m_childBreadcrumb->setVisible(false);
    }
}

void MainWindow::showChannelContextMenu(QWidget* parent, const TsChannelInfo& c,
                                        const QPoint& globalPos) {
    QMenu menu(this);
    menu.setObjectName(QStringLiteral("TsMenu"));
    connect(menu.addAction(QStringLiteral("编辑频道")), &QAction::triggered, this,
            [this, c] { showEditChannelDialog(c); });
    connect(menu.addAction(QStringLiteral("删除频道")), &QAction::triggered, this, [this, c] {
        if (QMessageBox::question(this, QStringLiteral("删除频道"),
                                  QStringLiteral("确定删除频道「%1」？此操作无法撤销。").arg(c.name))
            != QMessageBox::Yes)
            return;
        m_backend->deleteChannel(c.id);
    });
    menu.addSeparator();
    connect(menu.addAction(QStringLiteral("创建子频道")), &QAction::triggered, this, [this, c] {
        bool ok = false;
        const QString name = QInputDialog::getText(
            this, QStringLiteral("创建子频道"),
            QStringLiteral("在「%1」下创建子频道，名称：").arg(c.name), QLineEdit::Normal,
            QString(), &ok);
        if (ok && !name.trimmed().isEmpty())
            m_backend->createChannel(name.trimmed(), c.id);
    });
    connect(menu.addAction(QStringLiteral("创建频道")), &QAction::triggered, this, [this] {
        bool ok = false;
        const QString name = QInputDialog::getText(this, QStringLiteral("创建频道"),
                                                   QStringLiteral("频道名称："), QLineEdit::Normal,
                                                   QString(), &ok);
        if (ok && !name.trimmed().isEmpty())
            m_backend->createChannel(name.trimmed(), 0);
    });
    menu.addSeparator();
    /* 私语此频道（M5）：勾选即加入/移出私语目标 */
    auto* whisperAct = menu.addAction(QStringLiteral("私语此频道"));
    whisperAct->setCheckable(true);
    whisperAct->setChecked(m_whisperChannels.contains(c.id));
    connect(whisperAct, &QAction::toggled, this, [this, c](bool on) {
        if (on)
            m_whisperChannels.insert(c.id);
        else
            m_whisperChannels.remove(c.id);
        applyWhisperTargets();
    });
    if (!m_whisperClients.isEmpty() || !m_whisperChannels.isEmpty()) {
        connect(menu.addAction(QStringLiteral("清除私语目标")), &QAction::triggered, this,
                [this] { clearWhisperTargets(); });
    }
    menu.exec(globalPos);
}

void MainWindow::showEditChannelDialog(const TsChannelInfo& c) {
    QDialog dlg(this);
    dlg.setWindowTitle(QStringLiteral("编辑频道 - %1").arg(c.name));
    auto* form = new QFormLayout;
    auto* nameEdit = new QLineEdit(c.name, &dlg);
    form->addRow(QStringLiteral("名称"), nameEdit);
    auto* topicEdit = new QLineEdit(&dlg);
    topicEdit->setPlaceholderText(QStringLiteral("留空 = 不修改"));
    form->addRow(QStringLiteral("主题"), topicEdit);
    auto* pwEdit = new QLineEdit(&dlg);
    pwEdit->setEchoMode(QLineEdit::Password);
    pwEdit->setPlaceholderText(QStringLiteral("留空 = 不修改"));
    form->addRow(QStringLiteral("密码"), pwEdit);
    auto* clearPw = new QCheckBox(QStringLiteral("清除密码"), &dlg);
    clearPw->setObjectName(QStringLiteral("DspCheck"));
    form->addRow(QString(), clearPw);

    auto* buttons =
        new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &dlg);
    connect(buttons, &QDialogButtonBox::accepted, &dlg, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, &dlg, &QDialog::reject);

    auto* lay = new QVBoxLayout(&dlg);
    lay->addLayout(form);
    lay->addWidget(buttons);

    if (dlg.exec() != QDialog::Accepted)
        return;
    const QString name = nameEdit->text().trimmed();
    const QString topic = topicEdit->text().trimmed();
    QString password;
    if (clearPw->isChecked()) {
        /* 非空但内容为空 = 清除密码（与"未修改"的 null 区分） */
        password = QStringLiteral("");
    } else if (!pwEdit->text().isEmpty()) {
        password = pwEdit->text();
    }
    m_backend->editChannel(c.id,
                           name.isEmpty() ? QString() : name,
                           topic.isEmpty() ? QString() : topic,
                           password.isNull() ? QString() : password);
}

/* ---------------- 侧边栏 ---------------- */

void MainWindow::buildSidebar() {
    m_sidebar = new QWidget(this);
    m_sidebar->setObjectName(QStringLiteral("Sidebar"));
    m_sidebar->setProperty("collapsed", "false");
    m_sidebar->setFixedWidth(210);
    m_sidebar->setAttribute(Qt::WA_StyledBackground, true);

    auto* lay = new QVBoxLayout(m_sidebar);
    lay->setContentsMargins(6, 8, 6, 8);
    lay->setSpacing(8);

    m_collapseBtn = new QPushButton(m_sidebar);
    m_collapseBtn->setObjectName(QStringLiteral("CollapseButton"));
    m_collapseBtn->setFixedSize(36, 28);
    m_collapseBtn->setCursor(Qt::PointingHandCursor);
    m_collapseBtn->setText(QStringLiteral("«"));

    /* 右上角：聚合原版多级菜单与设置页的入口。
     * 展开态：gear 在右上角；折叠态：gear 移到展开按钮正下方。 */
    m_settingsBtn = new QPushButton(m_sidebar);
    m_settingsBtn->setObjectName(QStringLiteral("SettingsButton"));
    m_settingsBtn->setFixedSize(36, 28);
    m_settingsBtn->setCursor(Qt::PointingHandCursor);
    m_settingsBtn->setIcon(gearIcon());
    m_settingsBtn->setToolTip(QStringLiteral("设置与工具"));
    connect(m_settingsBtn, &QPushButton::clicked, this,
            [this] { showSettingsMenu(); });

    auto* topRow = new QWidget(m_sidebar);
    m_topRowGrid = new QGridLayout(topRow);
    m_topRowGrid->setContentsMargins(0, 0, 0, 0);
    m_topRowGrid->setSpacing(4);
    m_topRowGrid->addWidget(m_collapseBtn, 0, 0);
    m_topRowGrid->addWidget(m_settingsBtn, 0, 2);
    m_topRowGrid->setColumnStretch(1, 1);
    lay->addWidget(topRow);
    connect(m_collapseBtn, &QPushButton::clicked, this, &MainWindow::toggleSidebar);

    m_sideStack = new QStackedWidget(m_sidebar);
    lay->addWidget(m_sideStack, 1);

    /* 折叠页：头像列 */
    m_avatarRailScroll = new QScrollArea(m_sideStack);
    m_avatarRailScroll->setWidgetResizable(true);
    m_avatarRailScroll->setFrameShape(QFrame::NoFrame);
    m_avatarRailInner = new QWidget;
    m_avatarRailLay = new QVBoxLayout(m_avatarRailInner);
    m_avatarRailLay->setContentsMargins(0, 0, 0, 0);
    m_avatarRailLay->setSpacing(6);
    m_avatarRailLay->addStretch(1);
    m_avatarRailScroll->setWidget(m_avatarRailInner);
    m_sideStack->addWidget(m_avatarRailScroll);

    /* 展开页：用户行列表 */
    m_userListScroll = new QScrollArea(m_sideStack);
    m_userListScroll->setWidgetResizable(true);
    m_userListScroll->setFrameShape(QFrame::NoFrame);
    m_userListInner = new QWidget;
    m_userListLay = new QVBoxLayout(m_userListInner);
    m_userListLay->setContentsMargins(0, 0, 6, 0); /* 右侧留出滚动条与“戳”按钮空间 */
    m_userListLay->setSpacing(4);
    m_userListLay->addStretch(1);
    m_userListScroll->setWidget(m_userListInner);
    m_sideStack->addWidget(m_userListScroll);

    /* 底部：设备选择 + 静音开关 */
    auto* bottom = new QWidget(m_sidebar);
    bottom->setObjectName(QStringLiteral("SidebarBottom"));
    auto* bottomLay = new QVBoxLayout(bottom);
    bottomLay->setContentsMargins(0, 0, 0, 0);
    bottomLay->setSpacing(6);

    m_sideInDev = new QComboBox(bottom);
    m_sideOutDev = new QComboBox(bottom);
    m_sideInDev->setObjectName(QStringLiteral("DeviceCombo"));
    m_sideOutDev->setObjectName(QStringLiteral("DeviceCombo"));

    /* 静音开关放在设备选择框左侧 */
    m_micToggle = new QPushButton(bottom);
    m_micToggle->setObjectName(QStringLiteral("MuteToggle"));
    m_micToggle->setCheckable(true);
    m_micToggle->setToolTip(QStringLiteral("麦克风静音"));
    m_spkToggle = new QPushButton(bottom);
    m_spkToggle->setObjectName(QStringLiteral("MuteToggle"));
    m_spkToggle->setCheckable(true);
    m_spkToggle->setToolTip(QStringLiteral("扬声器静音"));
    m_micToggle->setFixedSize(36, 36);
    m_micToggle->setIconSize(QSize(20, 20));
    m_spkToggle->setFixedSize(36, 36);
    m_spkToggle->setIconSize(QSize(20, 20));
    refreshMuteIcons();

    auto* inRow = new QHBoxLayout;
    inRow->setSpacing(6);
    inRow->addWidget(m_micToggle);
    inRow->addWidget(m_sideInDev, 1);
    auto* outRow = new QHBoxLayout;
    outRow->setSpacing(6);
    outRow->addWidget(m_spkToggle);
    outRow->addWidget(m_sideOutDev, 1);
    m_inRowLay = inRow;
    m_outRowLay = outRow;
    bottomLay->addLayout(inRow);
    bottomLay->addLayout(outRow);
    lay->addWidget(bottom);
}

void MainWindow::toggleSidebar() {
    m_collapsed = !m_collapsed;
    m_sidebar->setProperty("collapsed", m_collapsed ? "true" : "false");
    repolish(m_sidebar);
    m_sideStack->setCurrentIndex(m_collapsed ? 0 : 1);
    m_collapseBtn->setText(m_collapsed ? QStringLiteral("»") : QStringLiteral("«"));
    m_sideInDev->setVisible(!m_collapsed);
    m_sideOutDev->setVisible(!m_collapsed);
    m_sidebar->setFixedWidth(m_collapsed ? 56 : 210);
    /* 折叠态：设置按钮排在展开按钮正下方，两者与头像/静音图标水平居中对齐 */
    m_topRowGrid->removeWidget(m_settingsBtn);
    if (m_collapsed) {
        m_topRowGrid->setColumnStretch(0, 1);
        m_topRowGrid->setColumnStretch(1, 0);
        m_topRowGrid->addWidget(m_settingsBtn, 1, 0, Qt::AlignHCenter);
        m_topRowGrid->setAlignment(m_collapseBtn, Qt::AlignHCenter);
        m_inRowLay->setAlignment(m_micToggle, Qt::AlignHCenter);
        m_outRowLay->setAlignment(m_spkToggle, Qt::AlignHCenter);
    } else {
        m_topRowGrid->setColumnStretch(0, 0);
        m_topRowGrid->setColumnStretch(1, 1);
        m_topRowGrid->addWidget(m_settingsBtn, 0, 2);
        m_topRowGrid->setAlignment(m_collapseBtn, Qt::Alignment());
        m_topRowGrid->setAlignment(m_settingsBtn, Qt::Alignment());
        m_inRowLay->setAlignment(m_micToggle, Qt::Alignment());
        m_outRowLay->setAlignment(m_spkToggle, Qt::Alignment());
    }
    m_settingsBtn->setVisible(true);
}

QWidget* MainWindow::makeUserRow(const TsUserInfo& u) {
    auto* row = new QWidget(m_userListInner);
    row->setObjectName(QStringLiteral("UserRow"));
    row->setAttribute(Qt::WA_StyledBackground, true);

    auto* lay = new QVBoxLayout(row);
    lay->setContentsMargins(6, 5, 6, 5);
    lay->setSpacing(2);

    auto* top = new QHBoxLayout;
    top->setSpacing(8);
    auto* avatar = new AvatarChip(row);
    avatar->setNickname(u.nickname);
    avatar->setTalking(u.talking);
    avatar->setWhispering(u.whispering);
    top->addWidget(avatar);

    auto* nick = new QLabel(u.nickname, row);
    nick->setObjectName(QStringLiteral("UserNick"));
    if (u.away)
        nick->setText(nick->text() + QStringLiteral("  (离开)"));
    top->addWidget(nick, 1);

    if (u.whispering) {
        auto* badge = new QLabel(QStringLiteral("私语"), row);
        badge->setObjectName(QStringLiteral("WhisperBadge"));
        badge->setToolTip(QStringLiteral("正在向你发送私语（定向语音）"));
        top->addWidget(badge);
    }

    auto* pokeBtn = new QPushButton(QStringLiteral("戳"), row);
    pokeBtn->setObjectName(QStringLiteral("PokeButton"));
    pokeBtn->setFixedHeight(26);
    pokeBtn->setCursor(Qt::PointingHandCursor);
    pokeBtn->setToolTip(QStringLiteral("戳一下"));
    connect(pokeBtn, &QPushButton::clicked, this, [this, u] { m_backend->poke(u.id); });
    top->addWidget(pokeBtn);

    lay->addLayout(top);

    auto* vol = new UserVolumeSlider(row);
    vol->setUserId(u.id);
    /* 重建行时恢复此前设置过的音量，避免被打断的调整 */
    vol->setValueDb(m_userVolumes.value(u.id, 0.f));
    connect(vol, &UserVolumeSlider::volumeChanged, this, [this](quint64 id, float db) {
        m_userVolumes.insert(id, db);
        m_backend->setUserVolume(id, db);
    });
    lay->addWidget(vol);

    row->setContextMenuPolicy(Qt::CustomContextMenu);
    connect(row, &QWidget::customContextMenuRequested, row,
            [this, u, row](const QPoint& pos) {
                showUserContextMenu(row, u, row->mapToGlobal(pos));
            });
    return row;
}

void MainWindow::rebuildUsers() {
    /* 保留滚动位置，重建用户列表不打断浏览 */
    QScrollBar* userBar = m_userListScroll ? m_userListScroll->verticalScrollBar() : nullptr;
    const int savedScroll = userBar ? userBar->value() : 0;
    /* 展开页 */
    while (QLayoutItem* it = m_userListLay->takeAt(0)) {
        if (QWidget* w = it->widget())
            w->deleteLater();
        delete it;
    }
    m_userListLay->addStretch(1);
    const quint64 cur = m_backend->currentChannel();
    for (const auto& u : m_backend->users()) {
        if (u.channelId == cur)
            m_userListLay->insertWidget(m_userListLay->count() - 1, makeUserRow(u));
    }
    if (userBar)
        userBar->setValue(savedScroll);
    /* 用户进出当前频道的通知音：按集合差分；连接后首次只填充不播，
     * 断开状态（列表被清空）不播声音 */
    QSet<quint64> curIds;
    for (const auto& u : m_backend->users())
        if (u.channelId == cur)
            curIds.insert(u.id);
    if (m_channelUsersSeeded && m_backend->isConnected() && !m_suppressPresenceSounds) {
        /* 音效包普遍只有 neutral_ 前缀的 switched_* 文件 */
        for (quint64 id : curIds)
            if (!m_lastChannelUsers.contains(id))
                playSound(QStringLiteral("neutral_switched_tocurrentchannel"));
        for (quint64 id : m_lastChannelUsers)
            if (!curIds.contains(id))
                playSound(QStringLiteral("neutral_switched_awayfromcurrentchannel"));
    }
    m_lastChannelUsers = curIds;
    m_channelUsersSeeded = true;
    /* 离开状态按钮与自身用户属性保持一致（服务器/他端修改时同步） */
    const quint64 self = m_backend->selfId();
    for (const auto& u : m_backend->users()) {
        if (u.id == self) {
            if (m_awayCheck->isChecked() != u.away) {
                QSignalBlocker blk(m_awayCheck);
                m_awayCheck->setChecked(u.away);
            }
            if (m_awayBtn->isChecked() != u.away)
                m_awayBtn->setChecked(u.away);
            break;
        }
    }
    rebuildAvatarRail();
}

void MainWindow::rebuildAvatarRail() {
    QScrollBar* railBar = m_avatarRailScroll ? m_avatarRailScroll->verticalScrollBar() : nullptr;
    const int savedScroll = railBar ? railBar->value() : 0;
    while (QLayoutItem* it = m_avatarRailLay->takeAt(0)) {
        if (QWidget* w = it->widget())
            w->deleteLater();
        delete it;
    }
    m_avatarRailLay->addStretch(1);
    const quint64 cur = m_backend->currentChannel();
    for (const auto& u : m_backend->users()) {
        if (u.channelId != cur)
            continue;
        auto* chip = new AvatarChip(m_avatarRailInner);
        chip->setNickname(u.nickname);
        chip->setTalking(u.talking);
        chip->setWhispering(u.whispering);
        chip->setContextMenuPolicy(Qt::CustomContextMenu);
        connect(chip, &QWidget::customContextMenuRequested, chip, [this, u, chip](const QPoint& pos) {
            /* 折叠态右键菜单同样给完整菜单，出现在鼠标处 */
            showUserContextMenu(chip, u, chip->mapToGlobal(pos));
        });
        m_avatarRailLay->insertWidget(m_avatarRailLay->count() - 1, chip, 0, Qt::AlignHCenter);
    }
    if (railBar)
        railBar->setValue(savedScroll);
}

void MainWindow::showUserContextMenu(QWidget* parent, const TsUserInfo& u,
                                     const QPoint& globalPos) {
    const quint64 selfId = m_backend->selfId();
    const bool isSelf = (u.id == selfId);

    QMenu menu(this);
    menu.setObjectName(QStringLiteral("TsMenu"));
    if (!isSelf)
        connect(menu.addAction(QStringLiteral("开始文字聊天")), &QAction::triggered, this,
                [this, u] { openChat(u.id); });
    if (!isSelf)
        connect(menu.addAction(QStringLiteral("戳一下")), &QAction::triggered, this,
                [this, u] { m_backend->poke(u.id); });
    connect(menu.addAction(QStringLiteral("设置简介")), &QAction::triggered, this, [this, u] {
        bool ok = false;
        const QString text = QInputDialog::getText(
            this, QStringLiteral("设置简介"),
            QStringLiteral("%1 的简介（服务器可见，保存后覆盖原内容）：").arg(u.nickname),
            QLineEdit::Normal, QString(), &ok);
        if (ok)
            m_backend->setClientDescription(u.id, text);
    });
    connect(menu.addAction(QStringLiteral("加入联系人")), &QAction::triggered, this, [this, u] {
        QStringList names = m_settings.value(QStringLiteral("contacts/names")).toStringList();
        if (!names.contains(u.nickname)) {
            names << u.nickname;
            m_settings.setValue(QStringLiteral("contacts/names"), names);
            toast(QStringLiteral("已把 %1 加入联系人").arg(u.nickname));
        } else {
            toast(QStringLiteral("%1 已在联系人中").arg(u.nickname));
        }
    });
    menu.addSeparator();
    /* 私语目标快捷操作（M5） */
    if (!isSelf) {
        auto* whisperAct = menu.addAction(QStringLiteral("私语此用户"));
        whisperAct->setCheckable(true);
        whisperAct->setChecked(m_whisperClients.contains(u.id));
        connect(whisperAct, &QAction::toggled, this, [this, u](bool on) {
            if (on)
                m_whisperClients.insert(u.id);
            else
                m_whisperClients.remove(u.id);
            applyWhisperTargets();
        });
    }
    if (!m_whisperClients.isEmpty() || !m_whisperChannels.isEmpty()) {
        connect(menu.addAction(QStringLiteral("清除私语目标")), &QAction::triggered, this,
                [this] { clearWhisperTargets(); });
    }
    menu.addSeparator();
    connect(menu.addAction(QStringLiteral("设置服务器组")), &QAction::triggered, this,
            [this, u] { showServerGroupDialog(u); });
    connect(menu.addAction(QStringLiteral("设置频道组")), &QAction::triggered, this,
            [this, u] { showChannelGroupDialog(u); });
    connect(menu.addAction(QStringLiteral("权限")), &QAction::triggered, this,
            [this, u] { showPermissionsDialog(u); });
    if (!isSelf) {
        menu.addSeparator();
        auto* muteAct = menu.addAction(QStringLiteral("静音此用户（本地）"));
        muteAct->setCheckable(true);
        muteAct->setChecked(m_mutedUsers.contains(u.id));
        connect(muteAct, &QAction::toggled, this, [this, u](bool on) {
            if (on)
                m_mutedUsers.insert(u.id);
            else
                m_mutedUsers.remove(u.id);
            m_backend->muteUser(u.id, on);
        });
        connect(menu.addAction(QStringLiteral("将此用户踢出服务器")), &QAction::triggered, this,
                [this, u] {
                    bool ok = false;
                    const QString reason = QInputDialog::getText(
                        this, QStringLiteral("踢出用户"),
                        QStringLiteral("踢出 %1 的原因（可选）：").arg(u.nickname),
                        QLineEdit::Normal, QString(), &ok);
                    if (!ok)
                        return;
                    if (QMessageBox::question(this, QStringLiteral("确认踢出"),
                                              QStringLiteral("确定将 %1 踢出服务器？").arg(u.nickname))
                        != QMessageBox::Yes)
                        return;
                    m_backend->kickUser(u.id, reason);
                });
        connect(menu.addAction(QStringLiteral("封禁用户")), &QAction::triggered, this, [this, u] {
            bool ok = false;
            const QString reason = QInputDialog::getText(
                this, QStringLiteral("封禁用户"),
                QStringLiteral("封禁 %1 的原因（可选）：").arg(u.nickname), QLineEdit::Normal,
                QString(), &ok);
            if (!ok)
                return;
            if (QMessageBox::question(this, QStringLiteral("确认封禁"),
                                      QStringLiteral("确定封禁 %1（永久）？").arg(u.nickname))
                != QMessageBox::Yes)
                return;
            m_backend->banUser(u.id, reason);
        });
    }
    menu.exec(globalPos);
}

/* ---------------- 私语目标（M5） ---------------- */

void MainWindow::applyWhisperTargets() {
    QList<quint64> clients = m_whisperClients.values();
    QList<quint64> channels = m_whisperChannels.values();
    std::sort(clients.begin(), clients.end());
    std::sort(channels.begin(), channels.end());
    m_backend->setWhisperTargets(clients, channels);
    updateWhisperUi();
}

void MainWindow::pruneWhisperTargets() {
    if (m_pruningWhisper)
        return;
    /* 断开后清空（core 侧断开时也会自动清除目标） */
    if (!m_backend->isConnected()) {
        if (!m_whisperClients.isEmpty() || !m_whisperChannels.isEmpty()) {
            m_whisperClients.clear();
            m_whisperChannels.clear();
            updateWhisperUi();
        }
        return;
    }
    /* 目标用户/频道已离开服务器时移除，保持按钮计数真实 */
    QSet<quint64> validClients;
    QSet<quint64> validChannels;
    const quint64 selfId = m_backend->selfId();
    for (const auto& u : m_backend->users())
        if (u.id != selfId)
            validClients.insert(u.id);
    for (const auto& c : m_backend->channels())
        validChannels.insert(c.id);
    bool changed = false;
    for (quint64 id : m_whisperClients)
        if (!validClients.contains(id)) {
            m_whisperClients.remove(id);
            changed = true;
        }
    for (quint64 id : m_whisperChannels)
        if (!validChannels.contains(id)) {
            m_whisperChannels.remove(id);
            changed = true;
        }
    if (changed) {
        m_pruningWhisper = true;
        applyWhisperTargets();
        m_pruningWhisper = false;
    }
}

void MainWindow::toggleWhisperClient(quint64 id) {
    if (m_whisperClients.contains(id))
        m_whisperClients.remove(id);
    else
        m_whisperClients.insert(id);
    applyWhisperTargets();
}

void MainWindow::toggleWhisperChannel(quint64 id) {
    if (m_whisperChannels.contains(id))
        m_whisperChannels.remove(id);
    else
        m_whisperChannels.insert(id);
    applyWhisperTargets();
}

void MainWindow::clearWhisperTargets() {
    if (m_whisperClients.isEmpty() && m_whisperChannels.isEmpty())
        return;
    m_whisperClients.clear();
    m_whisperChannels.clear();
    applyWhisperTargets();
}

void MainWindow::updateWhisperUi() {
    if (!m_whisperBtn)
        return;
    const int clients = m_whisperClients.size();
    const int channels = m_whisperChannels.size();
    if (clients == 0 && channels == 0) {
        m_whisperBtn->setText(QStringLiteral("私语…"));
        m_whisperBtn->setProperty("active", "false");
        m_whisperBtn->setToolTip(QStringLiteral("选择私语目标（定向语音，只发送给勾选的用户/频道）"));
    } else {
        QStringList parts;
        if (clients > 0)
            parts << QStringLiteral("%1 人").arg(clients);
        if (channels > 0)
            parts << QStringLiteral("%1 频道").arg(channels);
        m_whisperBtn->setText(QStringLiteral("私语中 · %1").arg(parts.join(QStringLiteral(" · "))));
        m_whisperBtn->setProperty("active", "true");
        /* 悬停提示具体目标名 */
        QStringList names;
        for (const auto& u : m_backend->users())
            if (m_whisperClients.contains(u.id))
                names << u.nickname;
        for (const auto& c : m_backend->channels())
            if (m_whisperChannels.contains(c.id))
                names << QStringLiteral("#%1").arg(c.name);
        m_whisperBtn->setToolTip(QStringLiteral("私语目标：%1\n点击修改，说话时只会发送给目标")
                                     .arg(names.join(QStringLiteral("、"))));
    }
    repolish(m_whisperBtn);
}

void MainWindow::showWhisperDialog() {
    QDialog dlg(this);
    dlg.setObjectName(QStringLiteral("WhisperDialog"));
    dlg.setAttribute(Qt::WA_StyledBackground, true);
    dlg.setWindowTitle(QStringLiteral("私语目标"));
    dlg.setModal(true);
    dlg.setMinimumWidth(560);
    dlg.setMinimumHeight(440);

    auto* lay = new QVBoxLayout(&dlg);
    lay->setSpacing(10);

    auto* hint = new QLabel(QStringLiteral(
        "勾选用户或频道后，你的语音只会发送给目标（按键说话 F8 或音量门触发均生效）。\n"
        "不选任何目标 = 恢复普通频道语音。"), &dlg);
    hint->setObjectName(QStringLiteral("WhisperHint"));
    hint->setWordWrap(true);
    lay->addWidget(hint);

    auto* cols = new QHBoxLayout;
    cols->setSpacing(12);

    /* 左：用户；右：频道 */
    auto makeList = [&dlg](const QString& title) {
        auto* box = new QVBoxLayout;
        auto* label = new QLabel(title, &dlg);
        label->setObjectName(QStringLiteral("WhisperColumnTitle"));
        box->addWidget(label);
        auto* list = new QListWidget(&dlg);
        list->setObjectName(QStringLiteral("WhisperList"));
        box->addWidget(list, 1);
        return std::pair<QVBoxLayout*, QListWidget*>{box, list};
    };
    auto [userBox, userList] = makeList(QStringLiteral("用户"));
    auto [chanBox, chanList] = makeList(QStringLiteral("频道"));
    cols->addLayout(userBox, 1);
    cols->addLayout(chanBox, 1);
    lay->addLayout(cols, 1);

    const auto& users = m_backend->users();
    const auto& chans = m_backend->channels();
    const quint64 selfId = m_backend->selfId();
    bool anyUser = false;
    for (const auto& u : users) {
        if (u.id == selfId)
            continue;
        QString label = u.nickname;
        for (const auto& c : chans)
            if (c.id == u.channelId)
                label += QStringLiteral(" · %1").arg(c.name);
        auto* item = new QListWidgetItem(label, userList);
        item->setFlags(item->flags() | Qt::ItemIsUserCheckable);
        item->setCheckState(m_whisperClients.contains(u.id) ? Qt::Checked : Qt::Unchecked);
        item->setData(Qt::UserRole, qlonglong(u.id));
        anyUser = true;
    }
    if (!anyUser)
        userList->addItem(QStringLiteral("（当前没有其他用户）"));
    bool anyChan = false;
    for (const auto& c : chans) {
        auto* item = new QListWidgetItem(c.name, chanList);
        item->setFlags(item->flags() | Qt::ItemIsUserCheckable);
        item->setCheckState(m_whisperChannels.contains(c.id) ? Qt::Checked : Qt::Unchecked);
        item->setData(Qt::UserRole, qlonglong(c.id));
        anyChan = true;
    }
    if (!anyChan)
        chanList->addItem(QStringLiteral("（当前没有频道）"));

    /* 按钮行 */
    auto* btnRow = new QHBoxLayout;
    auto* clearBtn = new QPushButton(QStringLiteral("清除全部"), &dlg);
    auto* cancelBtn = new QPushButton(QStringLiteral("取消"), &dlg);
    auto* okBtn = new QPushButton(QStringLiteral("应用"), &dlg);
    okBtn->setObjectName(QStringLiteral("PrimaryButton"));
    okBtn->setDefault(true);
    btnRow->addWidget(clearBtn);
    btnRow->addStretch(1);
    btnRow->addWidget(cancelBtn);
    btnRow->addWidget(okBtn);
    lay->addLayout(btnRow);

    connect(clearBtn, &QPushButton::clicked, &dlg, [userList, chanList] {
        for (int i = 0; i < userList->count(); ++i)
            userList->item(i)->setCheckState(Qt::Unchecked);
        for (int i = 0; i < chanList->count(); ++i)
            chanList->item(i)->setCheckState(Qt::Unchecked);
    });
    connect(okBtn, &QPushButton::clicked, &dlg, &QDialog::accept);
    connect(cancelBtn, &QPushButton::clicked, &dlg, &QDialog::reject);

    if (dlg.exec() != QDialog::Accepted)
        return;
    QSet<quint64> nextClients;
    for (int i = 0; i < userList->count(); ++i) {
        auto* item = userList->item(i);
        if (item->checkState() == Qt::Checked)
            nextClients.insert(quint64(item->data(Qt::UserRole).toULongLong()));
    }
    QSet<quint64> nextChannels;
    for (int i = 0; i < chanList->count(); ++i) {
        auto* item = chanList->item(i);
        if (item->checkState() == Qt::Checked)
            nextChannels.insert(quint64(item->data(Qt::UserRole).toULongLong()));
    }
    m_whisperClients = nextClients;
    m_whisperChannels = nextChannels;
    applyWhisperTargets();
}

/* 组管理（M3）：复选列表，确定后按差异逐个下发 */
void MainWindow::showServerGroupDialog(const TsUserInfo& u) {
    const QList<TsGroupInfo> groups = m_backend->serverGroups();
    if (groups.isEmpty()) {
        toast(QStringLiteral("无法获取服务器组列表（可能缺少权限）"));
        return;
    }
    QSet<quint64> mine;
    for (const TsGroupInfo& g : m_backend->userServerGroups(u.id))
        mine.insert(g.id);

    QDialog dlg(this);
    dlg.setWindowTitle(QStringLiteral("设置服务器组 - %1").arg(u.nickname));
    auto* list = new QListWidget(&dlg);
    for (const TsGroupInfo& g : groups) {
        auto* item = new QListWidgetItem(g.name, list);
        item->setFlags(item->flags() | Qt::ItemIsUserCheckable);
        item->setCheckState(mine.contains(g.id) ? Qt::Checked : Qt::Unchecked);
        item->setData(Qt::UserRole, qlonglong(g.id));
    }
    auto* buttons =
        new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &dlg);
    connect(buttons, &QDialogButtonBox::accepted, &dlg, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, &dlg, &QDialog::reject);
    auto* lay = new QVBoxLayout(&dlg);
    lay->addWidget(list);
    lay->addWidget(buttons);

    if (dlg.exec() != QDialog::Accepted)
        return;
    QSet<quint64> checked;
    for (int i = 0; i < list->count(); ++i) {
        if (list->item(i)->checkState() == Qt::Checked)
            checked.insert(list->item(i)->data(Qt::UserRole).toULongLong());
    }
    for (const TsGroupInfo& g : groups) {
        const bool now = checked.contains(g.id);
        if (now != mine.contains(g.id))
            m_backend->setUserServerGroup(u.id, g.id, now);
    }
}

void MainWindow::showChannelGroupDialog(const TsUserInfo& u) {
    const QList<TsGroupInfo> groups = m_backend->channelGroups();
    if (groups.isEmpty()) {
        toast(QStringLiteral("无法获取频道组列表（可能缺少权限）"));
        return;
    }
    const TsGroupInfo current = m_backend->userChannelGroup(u.id);

    QDialog dlg(this);
    dlg.setWindowTitle(QStringLiteral("设置频道组 - %1").arg(u.nickname));
    auto* list = new QListWidget(&dlg);
    for (const TsGroupInfo& g : groups) {
        auto* item = new QListWidgetItem(g.name, list);
        item->setData(Qt::UserRole, qlonglong(g.id));
        if (g.id == current.id)
            list->setCurrentItem(item);
    }
    auto* buttons =
        new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &dlg);
    connect(buttons, &QDialogButtonBox::accepted, &dlg, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, &dlg, &QDialog::reject);
    auto* lay = new QVBoxLayout(&dlg);
    lay->addWidget(list);
    lay->addWidget(buttons);

    if (dlg.exec() != QDialog::Accepted)
        return;
    auto* selected = list->currentItem();
    if (!selected)
        return;
    const quint64 id = selected->data(Qt::UserRole).toULongLong();
    if (id != current.id)
        m_backend->setUserChannelGroup(u.id, id);
}

void MainWindow::showPermissionsDialog(const TsUserInfo& u) {
    QDialog dlg(this);
    dlg.setWindowTitle(QStringLiteral("权限 - %1").arg(u.nickname));
    dlg.resize(360, 420);
    auto* list = new QListWidget(&dlg);
    list->addItem(QStringLiteral("加载中…"));
    auto* closeBtn = new QPushButton(QStringLiteral("关闭"), &dlg);
    connect(closeBtn, &QPushButton::clicked, &dlg, &QDialog::accept);
    auto* lay = new QVBoxLayout(&dlg);
    lay->addWidget(list, 1);
    lay->addWidget(closeBtn, 0);

    connect(m_backend, &TsBackend::userPermissionsReceived, &dlg,
            [list, id = u.id](quint64 clid, const QStringList& rows) {
                if (clid != id)
                    return;
                list->clear();
                if (rows.isEmpty()) {
                    list->addItem(QStringLiteral("（无显式权限）"));
                } else {
                    for (const QString& row : rows)
                        list->addItem(row);
                }
            });
    m_backend->requestUserPermissions(u.id);
    dlg.exec();
}

/* ---------------- 音频面板 ---------------- */

void MainWindow::buildAudioPanel() {
    m_gate = new GateSlider(this);
    m_gate->setObjectName(QStringLiteral("GateSlider"));
    connect(m_gate, &GateSlider::thresholdChanged, this, [this](float db) {
        m_settings.setValue(QStringLiteral("audio/gateThreshold"), double(db));
        m_backend->setGateThresholdDb(db);
    });
    m_gate->setThresholdDb(float(m_settings.value(QStringLiteral("audio/gateThreshold"), -30).toDouble()));
    m_backend->setGateThresholdDb(m_gate->thresholdDb());

    m_panelInDev = new QComboBox(this);
    m_panelOutDev = new QComboBox(this);
    m_panelInDev->setObjectName(QStringLiteral("DeviceCombo"));
    m_panelOutDev->setObjectName(QStringLiteral("DeviceCombo"));

    m_dspKeyboard = new QCheckBox(QStringLiteral("抑制键盘声"), this);
    m_dspEchoCancel = new QCheckBox(QStringLiteral("回声消除"), this);
    m_dspNoise = new QCheckBox(QStringLiteral("消除背景噪音"), this);
    m_dspDuck = new QCheckBox(QStringLiteral("说话时闪避他人音量"), this);
    for (auto* c : {m_dspKeyboard, m_dspEchoCancel, m_dspNoise, m_dspDuck})
        c->setObjectName(QStringLiteral("DspCheck"));
    m_dspKeyboard->setToolTip(QStringLiteral("抑制打字、机械键盘等瞬态敲击声"));
    m_dspNoise->setToolTip(QStringLiteral("降低风扇、电流声等稳态背景噪声"));
    m_dspDuck->setToolTip(QStringLiteral("开启后，我说话时其他用户的音量会临时衰减"));
    m_dspKeyboard->setChecked(
        m_settings.value(QStringLiteral("audio/dspTransient"), true).toBool());
    /* 回声消除为实验性（仅音箱场景需要，建议戴耳机时关闭） */
    m_dspEchoCancel->setChecked(
        m_settings.value(QStringLiteral("audio/dspEchoCancel"), false).toBool());
    m_dspEchoCancel->setToolTip(QStringLiteral("实验性：用音箱时建议开启，戴耳机请关闭"));
    m_dspNoise->setChecked(
        m_settings.value(QStringLiteral("audio/dspNoise"), true).toBool());
    /* 闪避默认关闭（与 core 的 0 dB 默认一致） */
    m_dspDuck->setChecked(
        m_settings.value(QStringLiteral("audio/dspDuck"), false).toBool());

    m_duckAmount = new QSlider(Qt::Horizontal, this);
    m_duckAmount->setRange(0, 40);
    m_duckAmount->setValue(m_settings.value(QStringLiteral("audio/duckDb"), 0).toInt());
    m_duckSpin = new QSpinBox(this);
    m_duckSpin->setRange(0, 40);
    m_duckSpin->setValue(m_duckAmount->value());
    m_duckSpin->setSuffix(QStringLiteral(" dB"));
    connect(m_duckAmount, &QSlider::valueChanged, m_duckSpin, &QSpinBox::setValue);
    connect(m_duckSpin, &QSpinBox::valueChanged, m_duckAmount, &QSlider::setValue);

    /* DSP 开关与闪避量实时下发到音频引擎并持久化 */
    auto pushDsp = [this] {
        m_backend->setNoiseReduction(m_dspNoise->isChecked());
        m_backend->setTransientSuppression(m_dspKeyboard->isChecked());
        m_backend->setEchoCancellation(m_dspEchoCancel->isChecked());
        const bool duckOn = m_dspDuck->isChecked();
        m_backend->setDuckDb(duckOn ? float(m_duckSpin->value()) : 0.f);
        m_duckAmount->setEnabled(duckOn);
        m_duckSpin->setEnabled(duckOn);
    };
    connect(m_dspNoise, &QCheckBox::toggled, this, [this, pushDsp](bool on) {
        m_settings.setValue(QStringLiteral("audio/dspNoise"), on);
        pushDsp();
    });
    connect(m_dspKeyboard, &QCheckBox::toggled, this, [this, pushDsp](bool on) {
        m_settings.setValue(QStringLiteral("audio/dspTransient"), on);
        pushDsp();
    });
    connect(m_dspEchoCancel, &QCheckBox::toggled, this, [this, pushDsp](bool on) {
        m_settings.setValue(QStringLiteral("audio/dspEchoCancel"), on);
        pushDsp();
    });
    connect(m_dspDuck, &QCheckBox::toggled, this, [this, pushDsp](bool on) {
        m_settings.setValue(QStringLiteral("audio/dspDuck"), on);
        pushDsp();
    });
    connect(m_duckSpin, &QSpinBox::valueChanged, this, [this, pushDsp](int v) {
        m_settings.setValue(QStringLiteral("audio/duckDb"), v);
        pushDsp();
    });
    pushDsp();

    m_pttBtn = new QPushButton(QStringLiteral("按键说话"), this);
    m_pttBtn->setObjectName(QStringLiteral("PttButton"));
    m_pttBtn->setCheckable(true);
    m_pttBtn->setToolTip(QStringLiteral("开启后仍遵循音量门逻辑"));
    connect(m_pttBtn, &QPushButton::toggled, this, [this](bool on) {
        refreshPttLabel();
        m_settings.setValue(QStringLiteral("audio/ptt"), on);
        if (!on && m_pttPressed) {
            m_pttPressed = false;
            m_backend->setPttPressed(false);
        }
        m_backend->setPttEnabled(on);
    });
    m_pttBtn->setChecked(m_settings.value(QStringLiteral("audio/ptt"), false).toBool());
    m_backend->setPttEnabled(m_pttBtn->isChecked());
    refreshPttLabel();

    /* 设备下拉：侧边栏与操作面板共用同一数据源 */
    for (auto* combo : {m_panelInDev, m_sideInDev}) {
        combo->addItems(m_backend->inputDevices());
        connect(combo, &QComboBox::currentTextChanged, this,
                [this](const QString& d) { m_backend->setInputDevice(d); });
    }
    for (auto* combo : {m_panelOutDev, m_sideOutDev}) {
        combo->addItems(m_backend->outputDevices());
        connect(combo, &QComboBox::currentTextChanged, this,
                [this](const QString& d) { m_backend->setOutputDevice(d); });
    }
    /* 面板与侧边栏的设备下拉保持同步（设置页打开时再与设置页同步） */
    auto linkCombos = [](QComboBox* a, QComboBox* b) {
        QObject::connect(a, &QComboBox::currentTextChanged, b, [a, b](const QString& t) {
            if (b->currentText() != t) {
                QSignalBlocker blk(b);
                b->setCurrentText(t);
            }
        });
        QObject::connect(b, &QComboBox::currentTextChanged, a, [a, b](const QString& t) {
            if (a->currentText() != t) {
                QSignalBlocker blk(a);
                a->setCurrentText(t);
            }
        });
    };
    linkCombos(m_panelInDev, m_sideInDev);
    linkCombos(m_panelOutDev, m_sideOutDev);

    connect(m_micToggle, &QPushButton::toggled, this, [this](bool on) {
        playSound(on ? QStringLiteral("mic_muted") : QStringLiteral("mic_activated"));
        refreshMuteIcons();
        m_backend->setInputMute(on);
    });
    connect(m_spkToggle, &QPushButton::toggled, this, [this](bool on) {
        playSound(on ? QStringLiteral("sound_muted") : QStringLiteral("sound_resumed"));
        refreshMuteIcons();
        m_backend->setOutputMute(on);
    });
}

/* ---------------- 身份区 ---------------- */

void MainWindow::buildIdentityArea() {
    m_identityBtn = new QPushButton(this);
    m_identityBtn->setObjectName(QStringLiteral("IdentityButton"));
    m_identityBtn->setFixedSize(36, 36);
    m_identityBtn->setCursor(Qt::PointingHandCursor);
    connect(m_identityBtn, &QPushButton::clicked, this, &MainWindow::showIdentityPopover);

    /* 离开状态 + 联系人（本地收藏）：与身份按钮并排的圆形小按钮 */
    m_awayBtn = new QPushButton(this);
    m_awayBtn->setObjectName(QStringLiteral("CircleToggle"));
    m_awayBtn->setCheckable(true);
    m_awayBtn->setFixedSize(36, 36);
    m_awayBtn->setCursor(Qt::PointingHandCursor);
    m_awayBtn->setToolTip(QStringLiteral("离开状态"));
    m_contactsBtn = new QPushButton(this);
    m_contactsBtn->setObjectName(QStringLiteral("CircleToggle"));
    m_contactsBtn->setFixedSize(36, 36);
    m_contactsBtn->setCursor(Qt::PointingHandCursor);
    m_contactsBtn->setToolTip(QStringLiteral("联系人（本地收藏，按昵称显示在线状态）"));
    connect(m_contactsBtn, &QPushButton::clicked, this, &MainWindow::showContactsDialog);

    m_identityPop = new QDialog(this, Qt::Popup | Qt::FramelessWindowHint);
    m_identityPop->setObjectName(QStringLiteral("IdentityPopover"));
    m_identityPop->setAttribute(Qt::WA_StyledBackground, true);
    auto* lay = new QVBoxLayout(m_identityPop);
    lay->setContentsMargins(16, 16, 16, 16);
    lay->setSpacing(10);

    m_nickEdit = new QLineEdit(m_identityPop);
    m_nickEdit->setObjectName(QStringLiteral("NicknameInput"));
    m_nickEdit->setPlaceholderText(QStringLiteral("昵称"));
    connect(m_nickEdit, &QLineEdit::editingFinished, this, [this] {
        m_backend->setNickname(m_nickEdit->text());
        m_settings.setValue(QStringLiteral("identity/nickname"), m_nickEdit->text());
    });

    m_awayCheck = new QCheckBox(QStringLiteral("离开状态"), m_identityPop);
    m_awayCheck->setObjectName(QStringLiteral("DspCheck"));
    /* m_awayBtn 在本函数更早处创建，这里两者都已存在才能连接 */
    connect(m_awayBtn, &QPushButton::clicked, m_awayCheck, &QCheckBox::setChecked);
    connect(m_awayCheck, &QCheckBox::toggled, this,
            [this](bool on) {
                playSound(on ? QStringLiteral("away_activated")
                             : QStringLiteral("away_deactivated"));
                m_awayBtn->setChecked(on);
                m_backend->setAway(on);
            });

    /* 多身份（M3）：身份决定服务器记住的是谁，切换后重新连接生效 */
    m_identityCombo = new QComboBox(m_identityPop);
    m_identityCombo->setObjectName(QStringLiteral("DeviceCombo"));
    connect(m_identityCombo, &QComboBox::activated, this, [this](int index) {
        if (index < 0)
            return;
        const QString name = m_identityCombo->itemText(index);
        if (name == m_backend->activeIdentity())
            return;
        m_backend->selectIdentity(name);
        if (m_backend->isConnected())
            toast(QStringLiteral("身份将在下次连接时生效"));
        refreshIdentities();
    });

    auto* idRow = new QWidget(m_identityPop);
    idRow->setAttribute(Qt::WA_StyledBackground, false);
    auto* idRowLay = new QHBoxLayout(idRow);
    idRowLay->setContentsMargins(0, 0, 0, 0);
    idRowLay->setSpacing(6);
    auto* addBtn = new QPushButton(QStringLiteral("新建"), idRow);
    addBtn->setObjectName(QStringLiteral("PttButton"));
    auto* delBtn = new QPushButton(QStringLiteral("删除"), idRow);
    delBtn->setObjectName(QStringLiteral("PttButton"));
    connect(addBtn, &QPushButton::clicked, this, [this] {
        bool ok = false;
        const QString name = QInputDialog::getText(this, QStringLiteral("新建身份"),
                                                   QStringLiteral("身份名称："), QLineEdit::Normal,
                                                   QStringLiteral("身份"), &ok);
        if (!ok || name.trimmed().isEmpty())
            return;
        m_backend->createIdentity(name.trimmed());
        refreshIdentities();
    });
    connect(delBtn, &QPushButton::clicked, this, [this] {
        const QString name = m_identityCombo->currentText();
        if (name.isEmpty())
            return;
        if (QMessageBox::question(this, QStringLiteral("删除身份"),
                                  QStringLiteral("确定删除身份「%1」？其私钥不可恢复。").arg(name))
            != QMessageBox::Yes)
            return;
        m_backend->deleteIdentity(name);
        refreshIdentities();
    });
    idRowLay->addWidget(addBtn, 1);
    idRowLay->addWidget(delBtn, 1);

    m_uidLabel = new QLabel(m_identityPop);
    m_uidLabel->setObjectName(QStringLiteral("ChildBreadcrumb"));
    m_uidLabel->setWordWrap(false);
    m_uidLabel->setFixedWidth(188);

    m_themeBtn = new QPushButton(m_identityPop);
    m_themeBtn->setObjectName(QStringLiteral("PttButton"));
    connect(m_themeBtn, &QPushButton::clicked, this, [this] {
        applyThemeChoice(Theme::instance().current() == QStringLiteral("light")
                             ? QStringLiteral("dark")
                             : QStringLiteral("light"));
    });

    lay->addWidget(new QLabel(QStringLiteral("昵称"), m_identityPop));
    lay->addWidget(m_nickEdit);
    lay->addWidget(m_awayCheck);
    lay->addWidget(new QLabel(QStringLiteral("身份"), m_identityPop));
    lay->addWidget(m_identityCombo);
    lay->addWidget(idRow);
    lay->addWidget(m_uidLabel);
    lay->addWidget(m_themeBtn);
    lay->addStretch(1);
    m_identityPop->setFixedWidth(220);

    /* 身份列表/UID 与按钮首字母的联动 */
    connect(m_backend, &TsBackend::identitiesUpdated, this, &MainWindow::refreshIdentities);
    connect(m_identityCombo, &QComboBox::currentTextChanged, this,
            [this](const QString&) { refreshIdentities(); });
    refreshIdentities();

    /* 身份按钮显示昵称首字母 */
    auto syncIdentity = [this] {
        const QString n = m_nickEdit->text().trimmed();
        m_identityBtn->setText(n.isEmpty() ? QStringLiteral("?")
                                           : QString(n.at(0)).toUpper());
        m_identityBtn->setToolTip(QStringLiteral("%1 · 用户身份").arg(n));
    };
    connect(m_nickEdit, &QLineEdit::textChanged, this, syncIdentity);
    connect(m_nickEdit, &QLineEdit::editingFinished, this, syncIdentity);
    refreshMuteIcons();
}

void MainWindow::showIdentityPopover() {
    refreshIdentities();
    m_themeBtn->setText(Theme::instance().current() == QStringLiteral("light")
                            ? QStringLiteral("切换深色")
                            : QStringLiteral("切换浅色"));
    m_identityPop->move(m_identityBtn->mapToGlobal(
        QPoint(m_identityBtn->width() - m_identityPop->width(),
               -m_identityPop->sizeHint().height() - 8)));
    m_identityPop->show();
}

void MainWindow::refreshMuteIcons() {
    if (!m_micToggle || !m_spkToggle)
        return;
    const QString theme = Theme::instance().current() == QStringLiteral("dark")
                              ? QStringLiteral("dark")
                              : QStringLiteral("light");
    const bool micMuted = m_micToggle->isChecked();
    const QIcon mic = assetIcon(micMuted
                                    ? QStringLiteral("mic-%1-muted-checked.png").arg(theme)
                                    : QStringLiteral("mic-%1.png").arg(theme));
    m_micToggle->setIcon(mic.isNull() ? micIcon(micMuted, micMuted) : mic);
    const bool spkMuted = m_spkToggle->isChecked();
    const QIcon spk = assetIcon(spkMuted
                                    ? QStringLiteral("speaker-%1-muted-checked.png").arg(theme)
                                    : QStringLiteral("speaker-%1.png").arg(theme));
    m_spkToggle->setIcon(spk.isNull() ? speakerIcon(spkMuted, spkMuted) : spk);
    if (m_awayBtn) {
        const QIcon away = assetIcon(m_awayBtn->isChecked()
                                         ? QStringLiteral("away-%1-checked.png").arg(theme)
                                         : QStringLiteral("away-%1.png").arg(theme));
        if (!away.isNull())
            m_awayBtn->setIcon(away);
    }
    if (m_contactsBtn) {
        const QIcon book = assetIcon(QStringLiteral("contacts-%1.png").arg(theme));
        if (!book.isNull())
            m_contactsBtn->setIcon(book);
    }
}

/* 联系人（本地收藏）：按昵称记忆，显示在线状态 */
void MainWindow::showContactsDialog() {
    QDialog dlg(this);
    dlg.setObjectName(QStringLiteral("WhisperDialog"));
    dlg.setAttribute(Qt::WA_StyledBackground, true);
    dlg.setWindowTitle(QStringLiteral("联系人"));
    dlg.setMinimumSize(340, 420);
    auto* lay = new QVBoxLayout(&dlg);
    lay->setSpacing(10);
    lay->addWidget(new QLabel(QStringLiteral("按昵称收藏；打开时显示当前在线状态。"), &dlg));
    auto* list = new QListWidget(&dlg);
    list->setObjectName(QStringLiteral("WhisperList"));
    lay->addWidget(list, 1);

    auto reload = [this, list] {
        list->clear();
        const QStringList names = m_settings.value(QStringLiteral("contacts/names")).toStringList();
        for (const QString& name : names) {
            bool online = false;
            for (const auto& u : m_backend->users())
                if (u.nickname == name) {
                    online = true;
                    break;
                }
            auto* item = new QListWidgetItem(
                QStringLiteral("%1 · %2").arg(name, online ? QStringLiteral("在线")
                                                           : QStringLiteral("离线")),
                list);
            item->setData(Qt::UserRole, name);
        }
    };
    reload();

    auto* btnRow = new QWidget(&dlg);
    auto* btnRowLay = new QHBoxLayout(btnRow);
    btnRowLay->setContentsMargins(0, 0, 0, 0);
    btnRowLay->setSpacing(8);
    auto* addBtn = new QPushButton(QStringLiteral("添加"), btnRow);
    auto* removeBtn = new QPushButton(QStringLiteral("移除"), btnRow);
    auto* closeBtn = new QPushButton(QStringLiteral("关闭"), btnRow);
    closeBtn->setObjectName(QStringLiteral("PrimaryButton"));
    btnRowLay->addWidget(addBtn);
    btnRowLay->addWidget(removeBtn);
    btnRowLay->addStretch(1);
    btnRowLay->addWidget(closeBtn);
    lay->addWidget(btnRow);

    auto saveNames = [this](const QStringList& names) {
        m_settings.setValue(QStringLiteral("contacts/names"), names);
    };
    connect(addBtn, &QPushButton::clicked, &dlg, [this, &dlg, reload, saveNames] {
        bool ok = false;
        const QString name = QInputDialog::getText(&dlg, QStringLiteral("添加联系人"),
                                                   QStringLiteral("昵称："), QLineEdit::Normal,
                                                   QString(), &ok);
        if (!ok || name.trimmed().isEmpty())
            return;
        QStringList names = m_settings.value(QStringLiteral("contacts/names")).toStringList();
        if (!names.contains(name.trimmed()))
            names << name.trimmed();
        saveNames(names);
        reload();
    });
    connect(removeBtn, &QPushButton::clicked, &dlg, [this, list, reload, saveNames] {
        auto* item = list->currentItem();
        if (!item)
            return;
        QStringList names = m_settings.value(QStringLiteral("contacts/names")).toStringList();
        names.removeAll(item->data(Qt::UserRole).toString());
        saveNames(names);
        reload();
    });
    connect(closeBtn, &QPushButton::clicked, &dlg, &QDialog::accept);

    dlg.exec();
}

/* 统一的主题切换入口：设置菜单 / 设置页 / 身份弹层共用，保证按钮文案同步 */
void MainWindow::applyThemeChoice(const QString& themeName) {
    if (Theme::instance().current() != themeName)
        Theme::instance().apply(themeName);
    m_settings.setValue(QStringLiteral("ui/theme"), themeName);
    if (m_themeBtn)
        m_themeBtn->setText(themeName == QStringLiteral("light") ? QStringLiteral("切换深色")
                                                                 : QStringLiteral("切换浅色"));
    refreshMuteIcons();
    refreshConnectButton();
}

void MainWindow::refreshIdentities() {    if (!m_identityCombo)
        return;
    const QString active = m_backend->activeIdentity();
    QSignalBlocker blk(m_identityCombo);
    m_identityCombo->clear();
    m_identityCombo->addItems(m_backend->identities());
    m_identityCombo->setCurrentText(active);
    const QString uid = m_backend->identityUid(active);
    m_uidLabel->setText(uid.isEmpty() ? QStringLiteral("（无 UID）")
                                      : QFontMetrics(m_uidLabel->font()).elidedText(
                                            uid, Qt::ElideMiddle, 188));
    m_uidLabel->setToolTip(uid);
}

/* 私聊（M4）：每个用户一个非模态窗口，复用已打开的 */
void MainWindow::openChat(quint64 userId) {
    if (m_chats.contains(userId) && m_chats.value(userId)) {
        ChatDialog* dlg = m_chats.value(userId).data();
        dlg->show();
        dlg->raise();
        dlg->activateWindow();
        return;
    }
    QString nick = QStringLiteral("用户 %1").arg(userId);
    for (const auto& u : m_backend->users())
        if (u.id == userId)
            nick = u.nickname;
    auto* dlg = new ChatDialog(m_backend, userId, nick, this);
    dlg->setAttribute(Qt::WA_DeleteOnClose);
    dlg->setNotifySound([this](const QString& e) { playSound(e); });
    connect(dlg, &ChatDialog::closed, this,
            [this](quint64 id) { m_chats.remove(id); });
    m_chats.insert(userId, dlg);
    dlg->show();
}

/* ---------------- 设置入口：多级菜单 + 详情设置页 ---------------- */

void MainWindow::showSettingsMenu() {
    QMenu menu(this);
    menu.setObjectName(QStringLiteral("TsMenu"));

    auto* settingsSub = menu.addMenu(QStringLiteral("设置"));
    auto* openAct = settingsSub->addAction(QStringLiteral("打开设置页…"));
    connect(openAct, &QAction::triggered, this, [this] {
        buildSettingsDialog();
        m_settingsDialog->show();
        m_settingsDialog->raise();
        m_settingsDialog->activateWindow();
    });
    settingsSub->addSeparator();
    auto* inSub = settingsSub->addMenu(QStringLiteral("输入设备"));
    for (const QString& d : m_backend->inputDevices()) {
        auto* a = inSub->addAction(d);
        a->setCheckable(true);
        a->setChecked(d == m_sideInDev->currentText());
        connect(a, &QAction::triggered, this,
                [this, d] { m_sideInDev->setCurrentText(d); });
    }
    auto* outSub = settingsSub->addMenu(QStringLiteral("输出设备"));
    for (const QString& d : m_backend->outputDevices()) {
        auto* a = outSub->addAction(d);
        a->setCheckable(true);
        a->setChecked(d == m_sideOutDev->currentText());
        connect(a, &QAction::triggered, this,
                [this, d] { m_sideOutDev->setCurrentText(d); });
    }
    auto* themeSub = settingsSub->addMenu(QStringLiteral("主题"));
    auto* lightAct = themeSub->addAction(QStringLiteral("浅色 (Latte)"));
    auto* darkAct = themeSub->addAction(QStringLiteral("深色 (Mocha)"));
    lightAct->setCheckable(true);
    darkAct->setCheckable(true);
    lightAct->setChecked(Theme::instance().current() == QStringLiteral("light"));
    darkAct->setChecked(Theme::instance().current() != QStringLiteral("light"));
    connect(lightAct, &QAction::triggered, this,
            [this] { applyThemeChoice(QStringLiteral("light")); });
    connect(darkAct, &QAction::triggered, this,
            [this] { applyThemeChoice(QStringLiteral("dark")); });

    auto* helpSub = menu.addMenu(QStringLiteral("帮助"));
    auto* aboutAct = helpSub->addAction(QStringLiteral("关于 Tomospeak"));
    connect(aboutAct, &QAction::triggered, this, [this] {
        QMessageBox::about(this, QStringLiteral("关于 Tomospeak"),
                           QStringLiteral("Tomospeak %1\n原生 Qt Widgets + tsclientlib\n"
                                          "风格基于 Catppuccin Latte/Mocha")
                               .arg(QStringLiteral(TOMOSPEAK_VERSION)));
    });

    /* 菜单出现在设置按钮正下方 */
    menu.exec(m_settingsBtn->mapToGlobal(QPoint(0, m_settingsBtn->height() + 4)));
}

void MainWindow::buildSettingsDialog() {
    if (m_settingsDialog) {
        m_settingsDialog->deleteLater();
        m_settingsDialog = nullptr;
    }
    m_settingsDialog = new QDialog(this);
    m_settingsDialog->setObjectName(QStringLiteral("SettingsDialog"));
    m_settingsDialog->setAttribute(Qt::WA_StyledBackground, true);
    m_settingsDialog->setWindowTitle(QStringLiteral("设置"));
    m_settingsDialog->resize(560, 420);

    auto* root = new QVBoxLayout(m_settingsDialog);
    root->setContentsMargins(0, 0, 0, 0);
    root->setSpacing(0);

    /* 左侧导航栏（同 web-tracking 设置页的 mantle rail） */
    auto* body = new QWidget;
    auto* bodyLay = new QHBoxLayout(body);
    bodyLay->setContentsMargins(0, 0, 0, 0);
    bodyLay->setSpacing(0);

    auto* nav = new QWidget(body);
    nav->setObjectName(QStringLiteral("SettingsNav"));
    nav->setFixedWidth(150);
    nav->setAttribute(Qt::WA_StyledBackground, true);
    auto* navLay = new QVBoxLayout(nav);
    navLay->setContentsMargins(10, 12, 10, 12);
    navLay->setSpacing(4);

    auto* pages = new QStackedWidget(body);
    auto* navGroup = new QButtonGroup(this);
    navGroup->setExclusive(true);
    const QStringList pageNames = {QStringLiteral("常规"), QStringLiteral("音频"),
                                   QStringLiteral("快捷键"), QStringLiteral("外观"),
                                   QStringLiteral("关于")};
    for (int i = 0; i < pageNames.size(); ++i) {
        auto* b = new QPushButton(pageNames[i], nav);
        b->setObjectName(QStringLiteral("SettingsNavItem"));
        b->setCheckable(true);
        b->setAutoExclusive(true);
        b->setCursor(Qt::PointingHandCursor);
        connect(b, &QPushButton::clicked, pages,
                [pages, i] { pages->setCurrentIndex(i); });
        navGroup->addButton(b);
        navLay->addWidget(b);
        if (i == 0)
            b->setChecked(true);
    }
    navLay->addStretch(1);
    bodyLay->addWidget(nav);
    bodyLay->addWidget(pages, 1);
    root->addWidget(body, 1);

    auto makePage = [pages](QWidget** out) {
        auto* w = new QWidget;
        auto* l = new QVBoxLayout(w);
        l->setContentsMargins(20, 18, 20, 18);
        l->setSpacing(10);
        pages->addWidget(w);
        if (out)
            *out = w;
        return l;
    };

    /* 常规 */
    auto* genLay = makePage(nullptr);
    auto* autoConn = new QCheckBox(QStringLiteral("启动时自动连接默认服务器"), m_settingsDialog);
    autoConn->setObjectName(QStringLiteral("DspCheck"));
    autoConn->setChecked(m_settings.value(QStringLiteral("behavior/autoConnect"), true).toBool());
    connect(autoConn, &QCheckBox::toggled, this, [this](bool on) {
        m_settings.setValue(QStringLiteral("behavior/autoConnect"), on);
    });
    genLay->addWidget(autoConn);
    genLay->addWidget(new QLabel(QStringLiteral("默认服务器在地址栏左侧的服务器名按钮中设置。"), m_settingsDialog));

    /* 通知音效：wav 文件名与事件同名，目录可自选 */
    genLay->addWidget(new QLabel(QStringLiteral("通知音效（wav 文件名与事件同名）"), m_settingsDialog));
    auto* soundRow = new QWidget(m_settingsDialog);
    auto* soundLay = new QHBoxLayout(soundRow);
    soundLay->setContentsMargins(0, 0, 0, 0);
    soundLay->setSpacing(6);
    auto* soundEn = new QCheckBox(QStringLiteral("启用"), soundRow);
    soundEn->setObjectName(QStringLiteral("DspCheck"));
    soundEn->setChecked(m_settings.value(QStringLiteral("sounds/enabled"), true).toBool());
    auto* soundDirEdit = new QLineEdit(soundRow);
    soundDirEdit->setPlaceholderText(QStringLiteral("留空使用内置音效包（assets/sounds，若存在）；也可指定其他 wav 目录"));
    soundDirEdit->setText(effectiveSoundDir());
    auto* browseBtn = new QPushButton(QStringLiteral("…"), soundRow);
    browseBtn->setFixedWidth(36);
    connect(browseBtn, &QPushButton::clicked, this, [this, soundDirEdit] {
        const QString dir = QFileDialog::getExistingDirectory(
            this, QStringLiteral("选择音效包目录"), soundDirEdit->text());
        if (!dir.isEmpty())
            soundDirEdit->setText(dir);
    });
    auto* testBtn = new QPushButton(QStringLiteral("试听"), soundRow);
    auto applySoundDir = [this, soundEn, soundDirEdit] {
        const QString dir = soundDirEdit->text().trimmed();
        m_settings.setValue(QStringLiteral("sounds/enabled"), soundEn->isChecked());
        m_settings.setValue(QStringLiteral("sounds/dir"), dir);
        m_backend->setNotificationDir(soundEn->isChecked() ? dir : QString());
        /* 目录有效性检查：音效包里必有 connected.wav，找不到就提示 */
        if (soundEn->isChecked() && !dir.isEmpty() &&
            !QFile::exists(dir + QStringLiteral("/connected.wav")))
            toast(QStringLiteral("未找到 %1/connected.wav，请检查音效包目录是否正确").arg(dir));
    };
    connect(soundEn, &QCheckBox::toggled, this, applySoundDir);
    connect(soundDirEdit, &QLineEdit::editingFinished, this, applySoundDir);
    connect(testBtn, &QPushButton::clicked, this, [this, applySoundDir] {
        applySoundDir();
        playSound(QStringLiteral("testsound"));
    });
    soundLay->addWidget(soundEn, 0);
    soundLay->addWidget(soundDirEdit, 1);
    soundLay->addWidget(browseBtn, 0);
    soundLay->addWidget(testBtn, 0);
    genLay->addWidget(soundRow);
    /* 通知音量：只放在设置页，滑块 0-100% 实时生效并持久化 */
    const int notifyVol = qBound(0, m_settings.value(QStringLiteral("sounds/volume"), 80).toInt(), 100);
    auto* volRow = new QWidget(m_settingsDialog);
    auto* volLay = new QHBoxLayout(volRow);
    volLay->setContentsMargins(0, 0, 0, 0);
    volLay->setSpacing(6);
    auto* volLabel = new QLabel(QStringLiteral("通知音量"), volRow);
    auto* volSlider = new QSlider(Qt::Horizontal, volRow);
    volSlider->setRange(0, 100);
    volSlider->setSingleStep(5);
    volSlider->setPageStep(10);
    volSlider->setValue(notifyVol);
    volSlider->setToolTip(QStringLiteral("通知音效播放音量（0% = 静音，100% = 原始音量）"));
    auto* volPct = new QLabel(QStringLiteral("%1%").arg(notifyVol), volRow);
    volPct->setFixedWidth(42);
    volPct->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    connect(volSlider, &QSlider::valueChanged, this, [this, volPct](int v) {
        volPct->setText(QStringLiteral("%1%").arg(v));
        m_settings.setValue(QStringLiteral("sounds/volume"), v);
        m_backend->setNotificationVolume(v / 100.0f);
    });
    volLay->addWidget(volLabel, 0);
    volLay->addWidget(volSlider, 1);
    volLay->addWidget(volPct, 0);
    genLay->addWidget(volRow);
    genLay->addStretch(1);

    /* 音频 */
    auto* audioLay = makePage(nullptr);
    audioLay->addWidget(new QLabel(QStringLiteral("音频的音量门与数字信号处理已固定在主界面操作面板中，这里只切换设备。"), m_settingsDialog));
    audioLay->addWidget(new QLabel(QStringLiteral("输入设备"), m_settingsDialog));
    auto* dlgInDev = new QComboBox(m_settingsDialog);
    dlgInDev->setObjectName(QStringLiteral("DeviceCombo"));
    dlgInDev->addItems(m_backend->inputDevices());
    dlgInDev->setCurrentText(m_sideInDev->currentText());
    audioLay->addWidget(dlgInDev);
    audioLay->addWidget(new QLabel(QStringLiteral("输出设备"), m_settingsDialog));
    auto* dlgOutDev = new QComboBox(m_settingsDialog);
    dlgOutDev->setObjectName(QStringLiteral("DeviceCombo"));
    dlgOutDev->addItems(m_backend->outputDevices());
    dlgOutDev->setCurrentText(m_sideOutDev->currentText());
    audioLay->addWidget(dlgOutDev);
    audioLay->addStretch(1);

    /* 多处设备框互相同步 */
    auto syncPair = [](QComboBox* a, QComboBox* b) {
        QObject::connect(a, &QComboBox::currentTextChanged, b, [a, b](const QString& t) {
            if (b->currentText() != t) {
                QSignalBlocker blk(b);
                b->setCurrentText(t);
            }
        });
        QObject::connect(b, &QComboBox::currentTextChanged, a, [a, b](const QString& t) {
            if (a->currentText() != t) {
                QSignalBlocker blk(a);
                a->setCurrentText(t);
            }
        });
    };
    connect(dlgInDev, &QComboBox::currentTextChanged, this,
            [this](const QString& d) { m_backend->setInputDevice(d); });
    connect(dlgOutDev, &QComboBox::currentTextChanged, this,
            [this](const QString& d) { m_backend->setOutputDevice(d); });
    syncPair(dlgInDev, m_sideInDev);
    syncPair(dlgInDev, m_panelInDev);
    syncPair(dlgOutDev, m_sideOutDev);
    syncPair(dlgOutDev, m_panelOutDev);

    /* 快捷键（可自定义，写入 QSettings shortcuts/*；应用窗口聚焦时生效） */
    auto* keysLay = makePage(nullptr);
    keysLay->addWidget(new QLabel(
        QStringLiteral("应用窗口聚焦时生效；点击输入框后按下新组合键即可修改（退格清空 = 禁用）："),
        m_settingsDialog));
    for (const auto& spec : kShortcutSpecs) {
        const QString id = QString::fromLatin1(spec.id);
        auto* row = new QWidget(m_settingsDialog);
        auto* rowLay = new QHBoxLayout(row);
        rowLay->setContentsMargins(0, 0, 0, 0);
        rowLay->setSpacing(10);
        auto* lbl = new QLabel(QString::fromUtf8(spec.label), row);
        lbl->setWordWrap(true);
        auto* edit = new QKeySequenceEdit(shortcutSeq(id), row);
        edit->setObjectName(QStringLiteral("ShortcutEdit"));
        edit->setMaximumSequenceLength(1);
        edit->setClearButtonEnabled(true);
        connect(edit, &QKeySequenceEdit::editingFinished, this, [this, edit, id] {
            const QKeySequence seq = edit->keySequence();
            m_shortcutSeqs.insert(id, seq);
            m_settings.setValue(QStringLiteral("shortcuts/") + id,
                                seq.toString(QKeySequence::PortableText));
            applyShortcuts();
            refreshPttLabel();
            refreshConnectButton();
            toast(seq.isEmpty() ? QStringLiteral("已禁用该快捷键")
                                : QStringLiteral("快捷键已保存：%1")
                                      .arg(seq.toString(QKeySequence::NativeText)));
        });
        rowLay->addWidget(lbl, 1);
        rowLay->addWidget(edit);
        keysLay->addWidget(row);
    }
    auto* resetKeys = new QPushButton(QStringLiteral("恢复默认快捷键"), m_settingsDialog);
    connect(resetKeys, &QPushButton::clicked, this, [this] {
        for (const auto& spec : kShortcutSpecs)
            m_settings.remove(QStringLiteral("shortcuts/") + QString::fromLatin1(spec.id));
        loadShortcuts();
        applyShortcuts();
        refreshPttLabel();
        refreshConnectButton();
        buildSettingsDialog();
        m_settingsDialog->show();
        toast(QStringLiteral("快捷键已恢复默认"));
    });
    keysLay->addWidget(resetKeys);
    auto* keysNote = new QLabel(
        QStringLiteral("全局快捷键（应用未聚焦时也响应）尚未实现，需要系统级按键监听支持。"),
        m_settingsDialog);
    keysNote->setObjectName(QStringLiteral("SettingsHint"));
    keysNote->setWordWrap(true);
    keysLay->addWidget(keysNote);
    keysLay->addStretch(1);

    /* 外观 */
    auto* lookLay = makePage(nullptr);
    auto* lightRadio = new QRadioButton(QStringLiteral("浅色 (Latte)"), m_settingsDialog);
    auto* darkRadio = new QRadioButton(QStringLiteral("深色 (Mocha)"), m_settingsDialog);
    (Theme::instance().current() == QStringLiteral("light") ? lightRadio : darkRadio)
        ->setChecked(true);
    connect(lightRadio, &QRadioButton::toggled, this, [this](bool on) {
        if (on)
            applyThemeChoice(QStringLiteral("light"));
    });
    connect(darkRadio, &QRadioButton::toggled, this, [this](bool on) {
        if (on)
            applyThemeChoice(QStringLiteral("dark"));
    });
    lookLay->addWidget(lightRadio);
    lookLay->addWidget(darkRadio);
    lookLay->addStretch(1);

    /* 关于 */
    auto* aboutLay = makePage(nullptr);
    auto* about = new QLabel(QStringLiteral(
        "<b>Tomospeak %1</b><br><br>"
        "原生 Qt Widgets 客户端，功能层基于开源 tsclientlib（Rust）。<br>"
        "支持私语（定向语音）、真实音频与 DSP、频道/用户组管理、多身份。<br>"
        "视觉风格继承自 Catppuccin Latte（浅色）/ Mocha（深色）。<br><br>"
        "Inter 字体遵循 SIL OFL 1.1 许可。").arg(QStringLiteral(TOMOSPEAK_VERSION)), m_settingsDialog);
    about->setTextFormat(Qt::RichText);
    about->setWordWrap(true);
    aboutLay->addWidget(about);
    aboutLay->addStretch(1);
}

/* ---------------- 通用 ---------------- */

void MainWindow::toast(const QString& text) {
    if (!m_toast) {
        m_toast = new QLabel(this);
        m_toast->setObjectName(QStringLiteral("Toast"));
        m_toast->setAttribute(Qt::WA_StyledBackground, true);
        m_toast->setAttribute(Qt::WA_TransparentForMouseEvents, true);
        m_toast->setWordWrap(true);
        m_toast->setAlignment(Qt::AlignCenter);
        m_toast->hide();
        m_toastTimer = new QTimer(this);
        m_toastTimer->setSingleShot(true);
        connect(m_toastTimer, &QTimer::timeout, m_toast, &QWidget::hide);
    }
    /* 按窗口宽度换行，长消息不再被截断 */
    const int maxW = qMin(460, qMax(width() - 48, 200));
    const QFontMetrics fm(m_toast->font());
    const QRect wide = fm.boundingRect(QRect(0, 0, maxW - 32, 10000), Qt::TextWordWrap, text);
    const int w = qMin(maxW, wide.width() + 36);
    const QRect wrapped =
        fm.boundingRect(QRect(0, 0, w - 32, 10000), Qt::TextWordWrap, text);
    m_toast->setFixedSize(w, wrapped.height() + 28);
    m_toast->setText(text);
    positionToast();
    m_toast->raise();
    m_toast->show();
    m_toastTimer->start(2600);
}

void MainWindow::positionToast() {
    if (!m_toast)
        return;
    m_toast->move((width() - m_toast->width()) / 2,
                  height() - m_toast->height() - 56);
}

void MainWindow::resizeEvent(QResizeEvent* e) {
    QMainWindow::resizeEvent(e);
    positionToast();
}

/* 通知音效（M4）：开关交给设置；目录已在启动/设置时交给 backend */
void MainWindow::playSound(const QString& event) {
    if (!m_settings.value(QStringLiteral("sounds/enabled"), true).toBool())
        return;
    m_backend->playNotification(event);
}

/* ---------------- 快捷键 ---------------- */

void MainWindow::loadShortcuts() {
    m_shortcutSeqs.clear();
    for (const auto& spec : kShortcutSpecs) {
        const QString id = QString::fromLatin1(spec.id);
        const QString saved = m_settings
                                  .value(QStringLiteral("shortcuts/") + id,
                                         QString::fromLatin1(spec.seq))
                                  .toString();
        m_shortcutSeqs.insert(id, QKeySequence(saved, QKeySequence::PortableText));
    }
}

QKeySequence MainWindow::shortcutSeq(const QString& id) const {
    return m_shortcutSeqs.value(id);
}

bool MainWindow::pttKeyMatches(QKeyEvent* e) const {
    const QKeyCombination combo = firstKey(shortcutSeq(QStringLiteral("ptt")));
    return combo.key() != Qt::Key_unknown && combo.key() == e->key() &&
           combo.keyboardModifiers() == e->modifiers();
}

/* 重建 QShortcut；按键说话（按住）不走 QShortcut，由 keyPressEvent 处理 */
void MainWindow::applyShortcuts() {
    qDeleteAll(m_shortcuts);
    m_shortcuts.clear();
    auto bind = [this](const char* id, auto handler) {
        const QKeySequence seq = shortcutSeq(QString::fromLatin1(id));
        if (seq.isEmpty())
            return;
        auto* sc = new QShortcut(seq, this);
        sc->setContext(Qt::WindowShortcut);
        connect(sc, &QShortcut::activated, this, handler);
        m_shortcuts << sc;
    };
    bind("disconnect", [this] {
        if (m_backend && m_backend->isConnected())
            m_backend->disconnect();
    });
    bind("mic_mute", [this] {
        if (m_micToggle)
            m_micToggle->toggle();
    });
    bind("spk_mute", [this] {
        if (m_spkToggle)
            m_spkToggle->toggle();
    });
    bind("sidebar", [this] { toggleSidebar(); });
    bind("settings", [this] {
        buildSettingsDialog();
        m_settingsDialog->show();
        m_settingsDialog->raise();
        m_settingsDialog->activateWindow();
    });
}

void MainWindow::refreshPttLabel() {
    if (!m_pttBtn)
        return;
    const QString key = shortcutSeq(QStringLiteral("ptt")).toString(QKeySequence::NativeText);
    m_pttBtn->setText(m_pttBtn->isChecked()
                          ? QStringLiteral("按键说话（按住 %1）").arg(key)
                          : QStringLiteral("按键说话"));
    m_pttBtn->setToolTip(QStringLiteral("开启后按住 %1 发送，仍遵循音量门；可在「设置 → 快捷键」修改")
                             .arg(key));
}

/* ---------------- 通用 ---------------- */

void MainWindow::closeEvent(QCloseEvent* e) {
    m_settings.setValue(QStringLiteral("ui/geometry"), saveGeometry());
    m_settings.setValue(QStringLiteral("last/address"), m_addressInput->text().trimmed());
    m_settings.setValue(QStringLiteral("identity/nickname"), m_nickEdit->text());

    /* 彻底退出：先优雅断开（发 C2S 断开包并等服务器确认），再关闭程序。
     * 否则连接任务随 core 析构被直接掐断，服务器上会残留 ghost 用户。
     * 先隐藏窗口，用户感知为立即关闭，最多等 2.5s。 */
    if (m_backend && m_backend->isConnected()) {
        hide();
        QEventLoop loop;
        QTimer guard;
        guard.setSingleShot(true);
        connect(&guard, &QTimer::timeout, &loop, &QEventLoop::quit);
        connect(m_backend, &TsBackend::disconnected, &loop, &QEventLoop::quit);
        m_backend->disconnect();
        guard.start(2500);
        loop.exec(QEventLoop::ExcludeUserInputEvents);
    }
    QMainWindow::closeEvent(e);
}

bool MainWindow::eventFilter(QObject* obj, QEvent* e) {
    if (obj == m_addressInput && !m_historyPop &&
        (e->type() == QEvent::MouseButtonPress || e->type() == QEvent::FocusIn)) {
        /* 空地址框获得焦点/点击 → 弹出连接历史（延迟到事件处理完后） */
        if (m_addressInput->text().trimmed().isEmpty() && !m_history.isEmpty() &&
            !m_backend->isConnected()) {
            QTimer::singleShot(0, this, &MainWindow::showHistoryPopup);
        }
    }
    return QMainWindow::eventFilter(obj, e);
}

/* 按键说话：开启后按住所配置的按键（默认 F8）才发送（仍受音量门限制） */
void MainWindow::keyPressEvent(QKeyEvent* e) {
    if (m_pttBtn && m_pttBtn->isChecked() && pttKeyMatches(e)) {
        if (!e->isAutoRepeat() && !m_pttPressed) {
            m_pttPressed = true;
            m_backend->setPttPressed(true);
        }
        e->accept();
        return;
    }
    QMainWindow::keyPressEvent(e);
}

void MainWindow::keyReleaseEvent(QKeyEvent* e) {
    if (m_pttBtn && m_pttBtn->isChecked() && pttKeyMatches(e)) {
        if (!e->isAutoRepeat() && m_pttPressed) {
            m_pttPressed = false;
            m_backend->setPttPressed(false);
        }
        e->accept();
        return;
    }
    QMainWindow::keyReleaseEvent(e);
}

void MainWindow::changeEvent(QEvent* e) {
    if (e->type() == QEvent::ActivationChange && !isActiveWindow() && m_pttPressed) {
        m_pttPressed = false;
        m_backend->setPttPressed(false);
    }
    QMainWindow::changeEvent(e);
}
