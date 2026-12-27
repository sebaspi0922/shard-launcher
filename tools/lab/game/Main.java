import java.nio.file.Files;
import java.nio.file.Path;

/** Stands in for the game: leaves its PID in the folder of the game and closes after a while. */
public class Main {
    public static void main(String[] args) throws Exception {
        Files.writeString(Path.of("played.txt"), Long.toString(ProcessHandle.current().pid()));
        Thread.sleep(12_000);
    }
}
