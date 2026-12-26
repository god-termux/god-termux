package dev.gpui.mobile;

/** Downloads through src/web.rs from the server that run.py starts. */
final class WebTest {
    private static String fetch(String url, int from) {
        Rust.on("fetch", null, url, from);
        return EditorTest.events().trim();
    }

    private static void same(String what, String actual, String expected) { EditorTest.same(what, actual, expected); }

    private static long sum(int from, int to) {
        long all = 0;
        for (int i = from; i < to; i++) all = all * 31 + i % 251;
        return all;
    }

    private static String got(int from, int size) {
        return "from Some(" + from + ") size " + (size - from) + " sum " + Long.toUnsignedString(sum(from, size));
    }

    static void run() {
        String url = System.getenv("TEST_URL");
        same("Whole file", fetch(url + "/file", 0), got(0, 200_000));
        same("Continued", fetch(url + "/file", 150_000), got(150_000, 200_000));
        same("Server without ranges", fetch(url + "/plain", 150_000), got(0, 200_000));
        same("Redirect", fetch(url + "/moved", 10), got(10, 200_000));
        same("Missing", fetch(url + "/none", 0), "error GitHub ответил кодом 404");
        same("Too long", fetch(url + "/long", 0), "error Загрузка остановлена: file too large");
        same("Nobody answers", fetch("http://127.0.0.1:1/", 0), "error Нет связи с GitHub. Проверьте интернет");
        String real = System.getenv("TEST_REAL_URL");
        if (real != null) System.out.println("REAL: " + fetch(real, 0) + " | " + fetch(real, 100));
    }
}
