import net.kdt.pojavlaunch.swift.*;
import com.google.gson.*;
import java.io.*;
import java.util.*;

public class SwiftTest {
    static int fails = 0;
    static void check(boolean ok, String what) { if (!ok) { fails++; System.out.println("FAIL: " + what); } else System.out.println("ok: " + what); }
    static JsonObject v(String date, String kind, String... games) {
        JsonObject o = new JsonObject();
        o.addProperty("date_published", date); o.addProperty("version_type", kind);
        JsonArray g = new JsonArray(); for (String s : games) g.add(new JsonPrimitive(s));
        o.add("game_versions", g);
        JsonArray l = new JsonArray(); l.add(new JsonPrimitive("fabric")); o.add("loaders", l);
        return o;
    }
    public static void main(String[] a) throws Exception {
        // tuning
        check(SwiftTuning.baselineHeapMb(2048) == 1024 && SwiftTuning.baselineHeapMb(8192) == 3072 && SwiftTuning.baselineHeapMb(16384) == 5120, "heap tiers");
        check(SwiftTuning.recommendedHeapMb(8192, 8000) == 3072, "roomy device gets full tier");
        check(SwiftTuning.recommendedHeapMb(8192, 2500) == 1300, "busy device capped by free RAM minus reserve");
        check(SwiftTuning.recommendedHeapMb(8192, 900) == 768, "playable floor");
        check(SwiftTuning.tier(12288, 8) == SwiftTuning.Tier.HIGH && SwiftTuning.tier(8192, 8) == SwiftTuning.Tier.MID && SwiftTuning.tier(4096, 8) == SwiftTuning.Tier.LOW, "tiers");
        List<String> f = SwiftTuning.jvmFlags(3072, 8);
        check(f.get(0).equals("-XX:+IgnoreUnrecognizedVMOptions"), "ignore-unrecognized comes first");
        check(f.contains("-XX:+UseParallelGC") && f.contains("-Xmn1024M") && f.contains("-XX:ParallelGCThreads=4"), "mobile flags");
        check(SwiftTuning.hasCollectorFlag(Arrays.asList("-XX:+UseG1GC")) && !SwiftTuning.hasCollectorFlag(Arrays.asList("-Xmx2G")), "user collector respected");
        // options
        File d = new File(System.getProperty("java.io.tmpdir"), "swift-opt-" + System.nanoTime());
        check(SwiftOptions.writeFirstLaunch(d, SwiftTuning.firstLaunchOptions(SwiftTuning.GraphicsClass.STANDARD)), "first launch writes");
        String text = new String(java.nio.file.Files.readAllBytes(new File(d, "options.txt").toPath()), "UTF-8");
        check(text.contains("renderDistance:6") && text.contains("maxFps:260") && text.contains("enableVsync:false"), "options content");
        java.nio.file.Files.write(new File(d, "options.txt").toPath(), "renderDistance:20\n".getBytes("UTF-8"));
        check(!SwiftOptions.writeFirstLaunch(d, SwiftTuning.firstLaunchOptions(SwiftTuning.GraphicsClass.LIGHT)), "never overwrites");
        check(new String(java.nio.file.Files.readAllBytes(new File(d, "options.txt").toPath()), "UTF-8").equals("renderDistance:20\n"), "player file untouched");
        // mods
        check("1.21.1".equals(SwiftMods.fabricGameVersion("fabric-loader-0.16.9-1.21.1")) && "26.3".equals(SwiftMods.fabricGameVersion("fabric-loader-0.17.0-26.3")), "fabric version parse");
        check(SwiftMods.fabricGameVersion("1.21.1") == null && SwiftMods.fabricGameVersion("quilt-loader-0.26.0-1.21.1") == null && SwiftMods.fabricGameVersion("fabric-loader-0.16.9") == null, "non-fabric ignored");
        JsonArray list = new JsonArray();
        list.add(v("2026-01-01", "release", "1.21.1")); list.add(v("2026-02-01", "beta", "1.21.1"));
        list.add(v("2026-03-01", "alpha", "1.21.1")); list.add(v("2026-01-15", "release", "1.21.1"));
        check(SwiftMods.chooseBest(list, "1.21.1", "fabric").get("date_published").getAsString().equals("2026-01-15"), "stable newest beats beta/alpha");
        JsonArray betaOnly = new JsonArray(); betaOnly.add(v("2026-02-01", "beta", "1.21.1"));
        check(SwiftMods.chooseBest(betaOnly, "1.21.1", "fabric") != null, "beta accepted if no release");
        JsonArray alphaOnly = new JsonArray(); alphaOnly.add(v("2026-03-01", "alpha", "1.21.1"));
        check(SwiftMods.chooseBest(alphaOnly, "1.21.1", "fabric") == null && SwiftMods.chooseBest(list, "1.19", "fabric") == null, "alpha/other-version rejected");
        for (String bad : new String[]{"", "a.txt", "../x.jar", "a/b.jar", "a\\b.jar", "x..jar"}) {
            try { SwiftMods.safeJarName(bad); check(false, "bad name " + bad); } catch (IOException e) { check(true, "rejects '" + bad + "'"); }
        }
        check(SwiftMods.safeJarName("sodium-1.0.jar").equals("sodium-1.0.jar"), "good jar name");
        List<JsonObject> chosen = new ArrayList<>();
        chosen.add(new JsonParser().parse("{\"project_id\":\"A\",\"name\":\"A\",\"dependencies\":[{\"dependency_type\":\"incompatible\",\"project_id\":\"B\"},{\"dependency_type\":\"incompatible\",\"project_id\":\"SOD\"},{\"dependency_type\":\"embedded\",\"project_id\":null}]}").getAsJsonObject());
        chosen.add(new JsonParser().parse("{\"project_id\":\"B\",\"name\":\"B\",\"dependencies\":[]}").getAsJsonObject());
        chosen.add(new JsonParser().parse("{\"project_id\":\"SOD\",\"name\":\"Sodium\",\"dependencies\":[]}").getAsJsonObject());
        SwiftMods.dropIncompatible(chosen, "SOD", s -> {});
        check(chosen.size() == 2 && chosen.get(0).get("project_id").getAsString().equals("A") && chosen.get(1).get("project_id").getAsString().equals("SOD"), "incompatible dropped, Sodium kept, null project_id tolerated");
        System.out.println(fails == 0 ? "ALL PASSED" : fails + " FAILED");
        System.exit(fails == 0 ? 0 : 1);
    }
}
