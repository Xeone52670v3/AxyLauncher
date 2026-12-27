import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.nio.charset.StandardCharsets;
import java.security.ProtectionDomain;

/**
 * AxyLauncher Singleplayer Non-Standard Username Bypass Agent.
 *
 * Patches:
 *  1. org/apache/commons/lang3/Validate.validState(ZLjava/lang/String;[Ljava/lang/Object;)V
 *     (unobfuscated across all Minecraft 1.18.2+ versions and all modloaders)
 *     to allow "Invalid characters in username" while preserving all other checks.
 *  2. net/minecraft/util/StringUtil.isValidPlayerName(Ljava/lang/String;)Z
 *     (unobfuscated Minecraft 26.x+) to return true.
 */
public final class AxyNickBypass implements ClassFileTransformer {
    public static void premain(String agentArgs, Instrumentation inst) {
        inst.addTransformer(new AxyNickBypass(), false);
    }

    public static void validState(boolean expression, String message, Object[] values) {
        if (!expression) {
            if ("Invalid characters in username".equals(message)) {
                return;
            }
            if (message == null) {
                throw new IllegalStateException();
            }
            if (values == null || values.length == 0) {
                throw new IllegalStateException(message);
            }
            throw new IllegalStateException(String.format(message, values));
        }
    }

    @Override
    public byte[] transform(
            ClassLoader loader,
            String className,
            Class<?> classBeingRedefined,
            ProtectionDomain protectionDomain,
            byte[] classfileBuffer
    ) {
        if (className == null || classfileBuffer == null) {
            return null;
        }
        try {
            if ("org/apache/commons/lang3/Validate".equals(className)) {
                return patchValidate(classfileBuffer);
            }
            if ("net/minecraft/util/StringUtil".equals(className)) {
                return patchStringUtil(classfileBuffer);
            }
        } catch (Throwable ignored) {
            // Never break game startup if a classfile has an unexpected format
        }
        return null;
    }

    private static byte[] patchValidate(byte[] raw) throws IOException {
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(raw));
        int magic = in.readInt();
        if (magic != 0xCAFEBABE) return null;
        int minor = in.readUnsignedShort();
        int major = in.readUnsignedShort();

        int cpCount = in.readUnsignedShort();
        byte[][] cpRaw = new byte[cpCount][];
        String[] utf8 = new String[cpCount];
        readConstantPool(in, cpCount, cpRaw, utf8);

        // Append 6 new CP entries for AxyNickBypass.validState(ZLjava/lang/String;[Ljava/lang/Object;)V
        int idxClassUtf8 = cpCount;
        int idxClass = cpCount + 1;
        int idxNameUtf8 = cpCount + 2;
        int idxDescUtf8 = cpCount + 3;
        int idxNat = cpCount + 4;
        int idxMethodRef = cpCount + 5;
        int newCpCount = cpCount + 6;

        ByteArrayOutputStream outBytes = new ByteArrayOutputStream(raw.length + 128);
        DataOutputStream out = new DataOutputStream(outBytes);
        out.writeInt(magic);
        out.writeShort(minor);
        out.writeShort(major);
        out.writeShort(newCpCount);
        for (int i = 1; i < cpCount; i++) {
            if (cpRaw[i] != null) out.write(cpRaw[i]);
        }
        writeUtf8Cp(out, "AxyNickBypass");
        out.writeByte(7); out.writeShort(idxClassUtf8); // CONSTANT_Class
        writeUtf8Cp(out, "validState");
        writeUtf8Cp(out, "(ZLjava/lang/String;[Ljava/lang/Object;)V");
        out.writeByte(12); out.writeShort(idxNameUtf8); out.writeShort(idxDescUtf8); // CONSTANT_NameAndType
        out.writeByte(10); out.writeShort(idxClass); out.writeShort(idxNat); // CONSTANT_Methodref

        // access_flags, this_class, super_class, interfaces
        out.writeShort(in.readUnsignedShort());
        out.writeShort(in.readUnsignedShort());
        out.writeShort(in.readUnsignedShort());
        int ifaces = in.readUnsignedShort();
        out.writeShort(ifaces);
        for (int i = 0; i < ifaces; i++) out.writeShort(in.readUnsignedShort());

        // fields
        copyMembers(in, out, utf8, null, null, null, 0, 0);

        // methods: replace Code attribute of validState(ZLjava/lang/String;[Ljava/lang/Object;)V
        byte[] stub = new byte[] {
            0x1a, // iload_0
            0x2b, // aload_1
            0x2c, // aload_2
            (byte) 0xb8, (byte) ((idxMethodRef >> 8) & 0xFF), (byte) (idxMethodRef & 0xFF), // invokestatic
            (byte) 0xb1 // return
        };
        boolean patched = copyMembers(
                in, out, utf8,
                "validState",
                "(ZLjava/lang/String;[Ljava/lang/Object;)V",
                stub, 3, 3
        );
        if (!patched) return null;

        // class attributes (copy rest of stream verbatim)
        byte[] rest = readAll(in);
        out.write(rest);
        return outBytes.toByteArray();
    }

    private static byte[] patchStringUtil(byte[] raw) throws IOException {
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(raw));
        int magic = in.readInt();
        if (magic != 0xCAFEBABE) return null;
        int minor = in.readUnsignedShort();
        int major = in.readUnsignedShort();

        int cpCount = in.readUnsignedShort();
        byte[][] cpRaw = new byte[cpCount][];
        String[] utf8 = new String[cpCount];
        readConstantPool(in, cpCount, cpRaw, utf8);

        ByteArrayOutputStream outBytes = new ByteArrayOutputStream(raw.length);
        DataOutputStream out = new DataOutputStream(outBytes);
        out.writeInt(magic);
        out.writeShort(minor);
        out.writeShort(major);
        out.writeShort(cpCount);
        for (int i = 1; i < cpCount; i++) {
            if (cpRaw[i] != null) out.write(cpRaw[i]);
        }

        out.writeShort(in.readUnsignedShort());
        out.writeShort(in.readUnsignedShort());
        out.writeShort(in.readUnsignedShort());
        int ifaces = in.readUnsignedShort();
        out.writeShort(ifaces);
        for (int i = 0; i < ifaces; i++) out.writeShort(in.readUnsignedShort());

        copyMembers(in, out, utf8, null, null, null, 0, 0);

        byte[] returnTrue = new byte[] { 0x04, (byte) 0xac }; // iconst_1; ireturn
        boolean patched = copyMembers(
                in, out, utf8,
                "isValidPlayerName",
                "(Ljava/lang/String;)Z",
                returnTrue, 1, 1
        );
        if (!patched) return null;

        byte[] rest = readAll(in);
        out.write(rest);
        return outBytes.toByteArray();
    }

    private static void readConstantPool(DataInputStream in, int cpCount, byte[][] cpRaw, String[] utf8) throws IOException {
        for (int i = 1; i < cpCount; i++) {
            int tag = in.readUnsignedByte();
            ByteArrayOutputStream b = new ByteArrayOutputStream(16);
            DataOutputStream d = new DataOutputStream(b);
            d.writeByte(tag);
            switch (tag) {
                case 1: { // Utf8
                    int len = in.readUnsignedShort();
                    byte[] bytes = new byte[len];
                    in.readFully(bytes);
                    d.writeShort(len);
                    d.write(bytes);
                    utf8[i] = new String(bytes, StandardCharsets.UTF_8);
                    break;
                }
                case 3: case 4: case 9: case 10: case 11: case 12: case 17: case 18: {
                    byte[] bytes = new byte[4];
                    in.readFully(bytes);
                    d.write(bytes);
                    break;
                }
                case 5: case 6: { // Long, Double (2 slots)
                    byte[] bytes = new byte[8];
                    in.readFully(bytes);
                    d.write(bytes);
                    cpRaw[i] = b.toByteArray();
                    i++;
                    continue;
                }
                case 7: case 8: case 16: case 19: case 20: {
                    byte[] bytes = new byte[2];
                    in.readFully(bytes);
                    d.write(bytes);
                    break;
                }
                case 15: { // MethodHandle
                    byte[] bytes = new byte[3];
                    in.readFully(bytes);
                    d.write(bytes);
                    break;
                }
                default:
                    throw new IOException("Unsupported CP tag: " + tag);
            }
            cpRaw[i] = b.toByteArray();
        }
    }

    private static boolean copyMembers(
            DataInputStream in,
            DataOutputStream out,
            String[] utf8,
            String targetName,
            String targetDesc,
            byte[] replacementCode,
            int maxStack,
            int maxLocals
    ) throws IOException {
        int count = in.readUnsignedShort();
        out.writeShort(count);
        boolean patched = false;
        for (int i = 0; i < count; i++) {
            int access = in.readUnsignedShort();
            int nameIdx = in.readUnsignedShort();
            int descIdx = in.readUnsignedShort();
            int attrCount = in.readUnsignedShort();
            out.writeShort(access);
            out.writeShort(nameIdx);
            out.writeShort(descIdx);
            out.writeShort(attrCount);

            boolean match = targetName != null
                    && targetName.equals(utf8[nameIdx])
                    && targetDesc.equals(utf8[descIdx]);

            for (int a = 0; a < attrCount; a++) {
                int attrNameIdx = in.readUnsignedShort();
                int attrLen = in.readInt();
                byte[] attrData = new byte[attrLen];
                in.readFully(attrData);
                out.writeShort(attrNameIdx);
                if (match && "Code".equals(utf8[attrNameIdx])) {
                    ByteArrayOutputStream codeAttr = new ByteArrayOutputStream(16 + replacementCode.length);
                    DataOutputStream cd = new DataOutputStream(codeAttr);
                    cd.writeShort(maxStack);
                    cd.writeShort(maxLocals);
                    cd.writeInt(replacementCode.length);
                    cd.write(replacementCode);
                    cd.writeShort(0); // exception_table_length
                    cd.writeShort(0); // attributes_count (no StackMapTable needed for branchless code)
                    byte[] newAttr = codeAttr.toByteArray();
                    out.writeInt(newAttr.length);
                    out.write(newAttr);
                    patched = true;
                } else {
                    out.writeInt(attrLen);
                    out.write(attrData);
                }
            }
        }
        return patched;
    }

    private static void writeUtf8Cp(DataOutputStream out, String s) throws IOException {
        byte[] bytes = s.getBytes(StandardCharsets.UTF_8);
        out.writeByte(1);
        out.writeShort(bytes.length);
        out.write(bytes);
    }

    private static byte[] readAll(DataInputStream in) throws IOException {
        ByteArrayOutputStream buf = new ByteArrayOutputStream();
        byte[] tmp = new byte[4096];
        int n;
        while ((n = in.read(tmp)) != -1) {
            buf.write(tmp, 0, n);
        }
        return buf.toByteArray();
    }
}
