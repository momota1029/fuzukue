"""Validate ZIP, XML and internal OOXML references with only the standard library."""
import posixpath
from xml.etree import ElementTree as ET
from zipfile import ZipFile

with ZipFile("lecture.pptx") as deck:
    assert deck.testzip() is None
    names = set(deck.namelist())
    assert "ppt/presentation.xml" in names
    for name in names:
        if name.endswith(".png"):
            continue
        data = deck.read(name)
        root = ET.fromstring(data)
        assert b"PRIVATE_SENTINEL" not in data
        assert "内部演習".encode() not in data
        assert b"same post" not in data
        if name.endswith(".rels"):
            directory = posixpath.dirname(posixpath.dirname(name))
            for rel in root:
                assert rel.get("TargetMode") != "External"
                path = posixpath.normpath(posixpath.join(directory, rel.get("Target")))
                assert path in names, path
    slide = deck.read("ppt/slides/slide1.xml")
    assert b"Draft &lt; &amp; text" in slide
    board = deck.read("ppt/slides/slide2.xml")
    assert b'prst="rightArrow"' in board and b'<a:t>Native text</a:t>' in board
    assert b"<p:sp>" in board and b'<a:pPr algn="ctr">' in board
