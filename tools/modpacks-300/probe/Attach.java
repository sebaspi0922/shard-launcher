import com.sun.tools.attach.VirtualMachine;

/** java Attach <pid> <probe.jar> <folder> */
public class Attach {
    public static void main(String[] a) throws Exception {
        VirtualMachine vm = VirtualMachine.attach(a[0]);
        try {
            vm.loadAgent(a[1], a[2]);
        } finally {
            vm.detach();
        }
    }
}
