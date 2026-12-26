"""Management screens, using shot-v3.py's disposable office and fake workers."""
import time


def exercise(desk, d, click, key, shot, wait, pace):
    try:
        wait(lambda: any(j["id"] == "parser" and j["status"] == "running"
                         for j in desk()["jobs"]), "active monitor row")
        desk("schedule", id="first", trigger=dict(kind="interval", minutes=360), limit=5)
        time.sleep(2 * pace)
        key("Control_L", "Shift_L", "o", delay=1.2)
        click(735, 62)
        shot("hub-overview", delay=1.2)
        click(1132, 325)
        shot("hub-task", delay=1.2)
        click(1096, 272)
        shot("hub-repeat", delay=1.2)
        click(298, 120)
        time.sleep(pace)
        click(1075, 176)
        wait(lambda: desk()["supervisor"]["enabled"], "enable automatic coordination")
        (d / "worker/release").touch()
        wait(lambda: desk()["supervisor"]["scores"], "worker metrics")
        time.sleep(2 * pace)
        shot("hub-supervisor", delay=1.2)
        click(397, 120)
        shot("hub-schedules", delay=1.2)
        assert len(desk()["schedules"]) == 1
    finally:
        (d / "worker/release").touch()
