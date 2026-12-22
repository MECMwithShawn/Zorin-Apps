import os

import pymupdf
import pytest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")


def make_pdf(path, pages=3, text="Page"):
    doc = pymupdf.open()
    for i in range(pages):
        page = doc.new_page(width=595, height=842)
        page.insert_text((72, 100), f"{text} {i + 1} Hello World", fontsize=14)
        page.insert_text((72, 130), "the quick brown fox jumps", fontsize=12)
    doc.set_toc([[1, "Start", 1], [2, "Second", 2]])
    doc.save(path)
    doc.close()
    return path


@pytest.fixture
def sample_pdf(tmp_path):
    return make_pdf(tmp_path / "sample.pdf")


@pytest.fixture
def make_sample(tmp_path):
    def _make(name="other.pdf", pages=2, text="Other"):
        return make_pdf(tmp_path / name, pages, text)
    return _make


@pytest.fixture
def win(qtbot, tmp_path, monkeypatch):
    from PySide6.QtCore import QSettings
    from PySide6.QtWidgets import QApplication, QMessageBox

    from axentra.ui.main_window import MainWindow
    from axentra.ui.theme import apply_theme
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: QMessageBox.StandardButton.Discard)
    apply_theme(QApplication.instance())
    w = MainWindow(QSettings(str(tmp_path / "settings.ini"), QSettings.Format.IniFormat), data_root=tmp_path / "data")
    qtbot.addWidget(w)
    w.resize(1200, 800)
    w.show()
    qtbot.waitExposed(w)
    return w
