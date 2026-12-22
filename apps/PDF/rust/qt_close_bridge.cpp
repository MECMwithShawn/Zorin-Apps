// Minimal virtual-event bridge for the generated Qt bindings. The decision
// whether a document may close and every application operation live in Rust.
#include <QObject>
#include <QWidget>
#include <QEvent>
#include <QCloseEvent>
#include <QMouseEvent>
#include <QKeyEvent>
#include <QContextMenuEvent>
#include <QTextEdit>
#include <QMimeData>
#include <QMenu>

class AxentraCloseBridge final : public QObject {
    void *context;
    bool (*may_close)(void *);
public:
    AxentraCloseBridge(QWidget *window, void *data, bool (*callback)(void *))
        : QObject(window), context(data), may_close(callback) {
        window->installEventFilter(this);
    }
    bool eventFilter(QObject *watched, QEvent *event) override {
        if (event->type() == QEvent::Close && !may_close(context)) {
            static_cast<QCloseEvent *>(event)->ignore();
            return true;
        }
        return QObject::eventFilter(watched, event);
    }
};

extern "C" void axentra_install_close_guard(QWidget *window, void *data,
                                           bool (*callback)(void *)) {
    new AxentraCloseBridge(window, data, callback);
}

// The generated bindings cannot override QObject::eventFilter in Rust.
// Forward input only; hit testing, editing, validation and persistence are Rust.
class AxentraInputBridge final : public QObject {
    void *context;
    bool (*callback)(void *, QWidget *, int, double, double, int, int);
public:
    AxentraInputBridge(QWidget *widget, void *data,
        bool (*handler)(void *, QWidget *, int, double, double, int, int))
        : QObject(widget), context(data), callback(handler) {
        widget->installEventFilter(this);
    }
    bool eventFilter(QObject *watched, QEvent *event) override {
        auto widget = qobject_cast<QWidget *>(watched);
        int kind = event->type() == QEvent::MouseButtonPress ? 1 :
            event->type() == QEvent::MouseMove ? 2 :
            event->type() == QEvent::MouseButtonRelease ? 3 : 0;
        if (kind) {
            auto mouse = static_cast<QMouseEvent *>(event);
            if (callback(context, widget, kind, mouse->localPos().x(), mouse->localPos().y(),
                kind == 2 ? int(mouse->buttons()) : int(mouse->button()), int(mouse->modifiers())))
                return true;
        } else if (event->type() == QEvent::KeyPress) {
            auto key = static_cast<QKeyEvent *>(event);
            if (callback(context, widget, 4, key->key(), 0, 0, int(key->modifiers())))
                return true;
        } else if (event->type() == QEvent::FocusOut) {
            callback(context, widget, 5, 0, 0, 0, 0);
        } else if (event->type() == QEvent::ContextMenu) {
            auto menu = static_cast<QContextMenuEvent *>(event);
            if (callback(context, widget, 6, menu->globalPos().x(), menu->globalPos().y(), 0, 0))
                return true;
        }
        return QObject::eventFilter(watched, event);
    }
};
extern "C" void axentra_install_input_bridge(QWidget *widget, void *data,
    bool (*handler)(void *, QWidget *, int, double, double, int, int)) {
    new AxentraInputBridge(widget, data, handler);
}

// Qt virtual-method adapter. Rust supplies the document's Copy permission;
// every clipboard/drag/primary-selection route uses this virtual method.
class AxentraPageTextEdit final : public QTextEdit {
    bool copyable;
public:
    AxentraPageTextEdit(QWidget *parent, bool allow_copy) : QTextEdit(parent), copyable(allow_copy) {}
    QMenu *safeMenu() {
        auto menu = createStandardContextMenu();
        menu->setParent(this);
        if (!copyable) {
            for (auto action : menu->actions()) {
                if (action->objectName() == "edit-copy" || action->objectName() == "edit-cut")
                    menu->removeAction(action);
            }
        }
        return menu;
    }
protected:
    QMimeData *createMimeDataFromSelection() const override {
        return copyable ? QTextEdit::createMimeDataFromSelection() : new QMimeData;
    }
    void keyPressEvent(QKeyEvent *event) override {
        if (!copyable && (event->matches(QKeySequence::Copy) || event->matches(QKeySequence::Cut))) {
            event->accept(); return;
        }
        QTextEdit::keyPressEvent(event);
    }
    void contextMenuEvent(QContextMenuEvent *event) override {
        auto menu = safeMenu();
        menu->exec(event->globalPos());
        menu->deleteLater();
    }
};
extern "C" QTextEdit *axentra_new_page_text_editor(QWidget *parent, bool allow_copy) {
    return new AxentraPageTextEdit(parent, allow_copy);
}
extern "C" QMenu *axentra_page_text_menu(QTextEdit *editor) {
    return static_cast<AxentraPageTextEdit *>(editor)->safeMenu();
}

#include <QApplication>
#include <QWindow>
// Forward native events and unavailable QWindow methods; Rust owns hit testing/actions.
class AxentraChromeBridge final : public QObject {
    QWidget *window, *header;
    void *context;
    bool (*callback)(void *, int, double, double, int, bool);
public:
    AxentraChromeBridge(QWidget *w, QWidget *h, void *data,
        bool (*handler)(void *, int, double, double, int, bool))
        : QObject(w), window(w), header(h), context(data), callback(handler) {
        qApp->installEventFilter(this);
    }
    ~AxentraChromeBridge() override { qApp->removeEventFilter(this); }
    bool eventFilter(QObject *watched, QEvent *event) override {
        auto widget = qobject_cast<QWidget *>(watched);
        if (!widget || widget->window() != window) return false;
        if (watched == window && event->type() == QEvent::WindowStateChange)
            callback(context, 4, 0, 0, 0, false);
        int kind = event->type() == QEvent::MouseButtonPress ? 1 :
            event->type() == QEvent::MouseButtonDblClick ? 3 :
            event->type() == QEvent::MouseMove ? 2 :
            event->type() == QEvent::MouseButtonRelease ? 5 : 0;
        if (kind) {
            auto mouse = static_cast<QMouseEvent *>(event);
            auto point = window->mapFromGlobal(mouse->globalPos());
            if (callback(context, kind, point.x(), point.y(), kind == 2 ? int(mouse->buttons()) : int(mouse->button()), widget == header)) return true;
        }
        return false;
    }
};
extern "C" void axentra_install_chrome_bridge(QWidget *window, QWidget *header, void *data,
    bool (*handler)(void *, int, double, double, int, bool)) {
    new AxentraChromeBridge(window, header, data, handler);
}
extern "C" bool axentra_window_move(QWidget *window) {
    return window->windowHandle() && window->windowHandle()->startSystemMove();
}
extern "C" bool axentra_window_resize(QWidget *window, int edges) {
    return window->windowHandle() && window->windowHandle()->startSystemResize(Qt::Edges(edges));
}
