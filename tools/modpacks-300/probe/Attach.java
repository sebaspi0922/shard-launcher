import com.sun.tools.attach.AgentLoadException;
import com.sun.tools.attach.VirtualMachine;

/** java Attach <pid> <probe.jar> <folder> */
public class Attach {
    public static void main(String[] a) throws Exception {
        VirtualMachine vm = VirtualMachine.attach(a[0]);
        try {
            vm.loadAgent(a[1], a[2]);
        } catch (AgentLoadException e) {
            // A Java 8 answers "0" and not "return code: 0", and the tool takes the success for an error.
            if (!String.valueOf(e.getMessage()).endsWith(": 0")) throw e;
        } finally {
            vm.detach();
        }
    }
}
