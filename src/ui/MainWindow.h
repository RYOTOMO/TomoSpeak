#pragma once
#include "bridge/TsBackend.h"
#include "bridge/MockBackend.h"
#include "ui/widgets/GateSlider.h"
#include <QHash>
#include <QKeySequence>
#include <QMainWindow>
#include <QLineEdit>
#include <QPointer>
#include <QPushButton>
#include <QComboBox>
#include <QCheckBox>
#include <QSpinBox>
#include <QSlider>
#include <QLabel>
#include <QListWidget>
#include <QDialog>
#include <QStackedWidget>
#include <QScrollArea>
#include <QSettings>
#include <QSet>
#include <QTimer>
#include <QVBoxLayout>

class ChatDialog;
class QShortcut;

class MainWindow : public QMainWindow {
    Q_OBJECT
public:
    explicit MainWindow(QWidget* parent = nullptr);

protected:
    void closeEvent(QCloseEvent*) override;
    void keyPressEvent(QKeyEvent*) override;
    void keyReleaseEvent(QKeyEvent*) override;
    void changeEvent(QEvent*) override;
    void resizeEvent(QResizeEvent*) override;
    bool eventFilter(QObject*, QEvent*) override;

private:
    /* --- 持久化 --- */
    struct ServerEntry {
        QString address;
        QString password;
        QString serverName;
        bool isDefault = false;
    };
    void loadSettings();
    void saveHistory();
    int defaultIndex() const;
    void setDefaultServer(int index);
    void rememberConnected(const QString& address);

    /* --- UI 构建 --- */
    void buildSidebar();
    void buildTopBar();
    void buildChannelArea();
    void buildAudioPanel();
    void buildIdentityArea();
    void buildSettingsDialog();
    void showSettingsMenu();
    QWidget* makeUserRow(const TsUserInfo& u);
    QPushButton* makeChannelChip(const TsChannelInfo& c);

    /* --- 交互 --- */
    void onConnectClicked();
    void showHistoryPopup();
    void onConnected(const QString& serverName);
    void onConnectFailed(const QString& reason);
    void onDisconnected(const QString& reason);
    void toggleSidebar();
    void rebuildChannels();
    void rebuildUsers();
    void rebuildAvatarRail();
    void showUserContextMenu(QWidget* parent, const TsUserInfo& u, const QPoint& globalPos);
    void showChannelContextMenu(QWidget* parent, const TsChannelInfo& c,
                                const QPoint& globalPos);
    void showEditChannelDialog(const TsChannelInfo& c);
    void showServerGroupDialog(const TsUserInfo& u);
    void showChannelGroupDialog(const TsUserInfo& u);
    void showPermissionsDialog(const TsUserInfo& u);
    void showIdentityPopover();
    void refreshIdentities();
    void openChat(quint64 userId);
    void playSound(const QString& event);
    void toast(const QString& text);
    void positionToast();
    void applyThemeChoice(const QString& themeName);
    void refreshMuteIcons();
    void refreshConnectButton();
    void refreshPttLabel();
    void showContactsDialog();
    QString effectiveSoundDir();

    /* --- 快捷键（可在设置页自定义，存于 QSettings shortcuts/*） --- */
    void loadShortcuts();
    void applyShortcuts();
    QKeySequence shortcutSeq(const QString& id) const;
    bool pttKeyMatches(QKeyEvent* e) const;
    QHash<QString, QKeySequence> m_shortcutSeqs;
    QList<QShortcut*> m_shortcuts;

    /* --- 私语（M5） --- */
    void showWhisperDialog();
    void applyWhisperTargets();
    void pruneWhisperTargets();
    void updateWhisperUi();
    void toggleWhisperClient(quint64 id);
    void toggleWhisperChannel(quint64 id);
    void clearWhisperTargets();

    TsBackend* m_backend = nullptr;

    /* 顶栏 */
    QLineEdit* m_addressInput = nullptr;
    QPushButton* m_connectBtn = nullptr;
    QPushButton* m_serverNameBtn = nullptr;
    QList<ServerEntry> m_history;
    QPointer<QDialog> m_historyPop;
    QSettings m_settings;

    /* 侧边栏 */
    QWidget* m_sidebar = nullptr;
    QStackedWidget* m_sideStack = nullptr;
    QScrollArea* m_avatarRailScroll = nullptr;
    QScrollArea* m_userListScroll = nullptr;
    QWidget* m_avatarRailInner = nullptr;
    QWidget* m_userListInner = nullptr;
    QVBoxLayout* m_avatarRailLay = nullptr;
    QVBoxLayout* m_userListLay = nullptr;
    QPushButton* m_collapseBtn = nullptr;
    QPushButton* m_settingsBtn = nullptr;
    QPushButton* m_micToggle = nullptr;
    QPushButton* m_spkToggle = nullptr;
    QComboBox* m_sideInDev = nullptr;
    QComboBox* m_sideOutDev = nullptr;
    QGridLayout* m_topRowGrid = nullptr;
    QHBoxLayout* m_inRowLay = nullptr;
    QHBoxLayout* m_outRowLay = nullptr;
    bool m_collapsed = false;

    /* 频道区 */
    QScrollArea* m_channelScroll = nullptr;
    QWidget* m_channelInner = nullptr;
    QVBoxLayout* m_channelLay = nullptr;
    QList<QLayout*> m_channelRowLayouts; /* 预留两行：根行 + 子频道行 */
    QLabel* m_childBreadcrumb = nullptr;
    quint64 m_expandedChannel = 0;

    /* 音频面板 */
    GateSlider* m_gate = nullptr;
    QComboBox* m_panelInDev = nullptr;
    QComboBox* m_panelOutDev = nullptr;
    QCheckBox* m_dspKeyboard = nullptr;
    QCheckBox* m_dspEchoCancel = nullptr;
    QCheckBox* m_dspNoise = nullptr;
    QCheckBox* m_dspDuck = nullptr;
    QSlider* m_duckAmount = nullptr;
    QSpinBox* m_duckSpin = nullptr;
    QPushButton* m_pttBtn = nullptr;
    QPushButton* m_whisperBtn = nullptr;
    bool m_pttPressed = false;

    /* 私语（M5） */
    QSet<quint64> m_whisperClients;
    QSet<quint64> m_whisperChannels;
    bool m_pruningWhisper = false;

    /* 身份 */
    QPushButton* m_identityBtn = nullptr;
    QPushButton* m_awayBtn = nullptr;
    QPushButton* m_contactsBtn = nullptr;
    QDialog* m_identityPop = nullptr;
    QLineEdit* m_nickEdit = nullptr;
    QCheckBox* m_awayCheck = nullptr;
    QPushButton* m_themeBtn = nullptr;
    QComboBox* m_identityCombo = nullptr;
    QLabel* m_uidLabel = nullptr;
    QSet<quint64> m_mutedUsers;
    QHash<quint64, float> m_userVolumes;
    bool m_suppressPresenceSounds = false;

    /* Toast 气泡（复用同一个控件，自动换行并随窗口缩放重新定位） */
    QLabel* m_toast = nullptr;
    QTimer* m_toastTimer = nullptr;

    /* 私聊（M4） */
    QHash<quint64, QPointer<ChatDialog>> m_chats;

    /* 通知音效（M4）：当前频道用户进出差分 */
    QSet<quint64> m_lastChannelUsers;
    bool m_channelUsersSeeded = false;

    /* 设置 */
    QDialog* m_settingsDialog = nullptr;
};
