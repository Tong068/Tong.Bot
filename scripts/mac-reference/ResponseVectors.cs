// Independently constructed synthetic server replies, accepted by the actual
// reference response parser. These are NOT QQ captures or proof of acceptance.
using System.Buffers.Binary;
using System.Reflection;
using Lagrange.Core;
using Lagrange.Core.Events;
using Lagrange.Core.Internal.Events.Login;
using Lagrange.Core.Internal.Packets.Login;
using Lagrange.Core.Internal.Services.Login;
using Lagrange.Core.Utility;
using Lagrange.Core.Utility.Binary;
using Lagrange.Core.Utility.Cryptography;

internal static class ResponseVectors
{
    private static byte[] Tlv(ushort tag, byte[] value)
    {
        var b = new byte[value.Length + 4];
        BinaryPrimitives.WriteUInt16BigEndian(b, tag);
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(2), checked((ushort)value.Length));
        value.CopyTo(b, 4); return b;
    }
    private static byte[] QrPlain(bool liveShape = false)
    {
        using var b = new BinaryPacket(512);
        b.Write((ushort)0); b.Write(1600001602); b.Write((byte)0);
        b.Write("synthetic-response-sig"u8, Prefix.Int16 | Prefix.LengthOnly);
        var meta = ProtoHelper.Serialize(new QrExtInfo {
            DevInfo = new() { DevType = "Mac", DevName = "Synthetic" },
            QrUrl = "https://example.invalid/synthetic-qr", QrSig = "synthetic",
            GenInfo = new() { ClientType = 1, ClientVer = 54395, ClientAppid = 1600001602, Field6 = 1 }
        }).ToArray();
        if (liveShape)
        {
            // Redacted reconstruction of the observed shape only. No real QR
            // URL, signature or payload is retained. QrExtInfo does not model
            // tag8; run the actual generated parser's extension skipping.
            meta = ProtoHelper.Serialize(new QrExtInfo {
                QrUrl = "https://example.invalid/" + new string('q', 44),
                QrSig = new string('s', 32),
            }).ToArray();
            meta = [.. meta, 0x40, 0x01];
        }
        b.Write((ushort)3);
        b.Write(Tlv(0x17, [0x89, .. "PNG\r\n\x1a\nsynthetic"u8.ToArray()]));
        b.Write(Tlv(0xd1, meta)); b.Write(Tlv(0x44, [1, 2, 3])); // extension, no Linux timing TLV
        var content = b.ToArray();
        var db = new byte[44 + content.Length];
        db[0] = 2; BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(1), checked((ushort)db.Length));
        BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(3), 0x31);
        db.AsSpan(5, 21).Fill(7); db[26] = 1;
        BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(27), 7);
        BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(29), 50);
        BinaryPrimitives.WriteUInt32BigEndian(db.AsSpan(31), 19);
        content.CopyTo(db, 43); db[^1] = 3;
        var result = new byte[db.Length + 5]; result[0] = 1; result[1] = 0;
        BinaryPrimitives.WriteUInt16BigEndian(result.AsSpan(2), checked((ushort)db.Length));
        result[4] = 9; db.CopyTo(result, 5); return result;
    }
    private static byte[] Frame(byte flag, byte encryption, byte state, byte[] cipher)
    {
        var b = new byte[17 + cipher.Length]; b[0] = 2;
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(1), checked((ushort)b.Length));
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(3), 8001);
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(5), 0x812);
        b[13] = flag; b[14] = encryption; b[15] = state;
        cipher.CopyTo(b, 16); b[^1] = 3; return b;
    }
    internal static void Export(BotContext bot, WtLogin wt, byte[] shared, SortedDictionary<string, string> vectors)
    {
        void Add(string key, byte[] b) => vectors[key] = Convert.ToHexString(b).ToLowerInvariant();
        var plain = QrPlain(); Add("response_qr_plain", plain);
        var reply = Frame(1, 0, 0, TeaProvider.Encrypt(plain, shared));
        Add("response_shared", reply);
        var random = Frame(3, 0, 180, TeaProvider.Encrypt(plain, bot.Keystore.WLoginSigs.RandomKey));
        Add("response_random", random);
        var secret = new byte[28]; secret[3] = 24; secret.AsSpan(4).Fill(2);
        var peer = new EcdhProvider(EllipticCurve.Secp192K1, secret);
        var key = peer.KeyExchange(bot.Keystore.Secp192K1.PackPublic(false), true);
        var packets = new List<byte[]> { reply, random };
        foreach (bool compressed in new[] { true, false })
        {
            using var outer = new BinaryPacket(512);
            outer.Write(peer.PackPublic(compressed), Prefix.Int16 | Prefix.LengthOnly);
            outer.Write(TeaProvider.Encrypt(plain, key));
            var frame = Frame(1, 4, 0, TeaProvider.Encrypt(outer.CreateReadOnlySpan(), shared));
            Add(compressed ? "response_ecdh_compressed" : "response_ecdh_uncompressed", frame);
            packets.Add(frame);
        }
        foreach (var packet in packets)
        {
            var decoded = wt.Parse(packet.ToArray(), out var cmd).ToArray();
            // WtLogin.Parse returns CreateDecryptSpan, including TEA's seven
            // zero tail bytes; ParseCode2dPacket then bounds by the inner length.
            if (cmd != 0x812 || decoded.Length != plain.Length + 7
                || !decoded.AsSpan(0, plain.Length).SequenceEqual(plain)
                || decoded.AsSpan(plain.Length).ContainsAnyExcept((byte)0)) throw new Exception("Reference OICQ response mismatch");
            var service = new TransEmpService();
            var parse = typeof(TransEmpService).GetMethod("Parse", BindingFlags.Instance | BindingFlags.NonPublic)!;
            var result = ((ValueTask<ProtocolEvent>)parse.Invoke(service, [new ReadOnlyMemory<byte>(packet.ToArray()), bot])!).GetAwaiter().GetResult();
            if (result is not TransEmp31EventResp qr || !qr.QrSig.AsSpan().SequenceEqual("synthetic-response-sig"u8)
                || qr.Url != "https://example.invalid/synthetic-qr") throw new Exception("Reference TransEmp response mismatch");
        }
        var extendedPlain = QrPlain(true);
        var extendedPacket = Frame(1, 0, 0, TeaProvider.Encrypt(extendedPlain, shared));
        var extendedService = new TransEmpService();
        var extendedParse = typeof(TransEmpService).GetMethod("Parse", BindingFlags.Instance | BindingFlags.NonPublic)!;
        var extendedResult = ((ValueTask<ProtocolEvent>)extendedParse.Invoke(extendedService, [new ReadOnlyMemory<byte>(extendedPacket), bot])!).GetAwaiter().GetResult();
        if (extendedResult is not TransEmp31EventResp extendedQr
            || extendedQr.Url != "https://example.invalid/" + new string('q', 44)
            || !extendedQr.QrSig.AsSpan().SequenceEqual("synthetic-response-sig"u8))
            throw new Exception("Reference real-shape QR extension mismatch");
        Add("response_qr_tag8_plain", extendedPlain);
        foreach (bool extraTicket in new[] { false, true })
        {
            using var proofBody = new BinaryPacket(256);
            proofBody.Write((ushort)0); proofBody.Write(1600001602); proofBody.Write((byte)0);
            proofBody.Write(12345678L); proofBody.Write(0); proofBody.Write((ushort)(extraTicket ? 2 : 1));
            proofBody.Write(Tlv(0x3f, "synthetic-device-proof"u8.ToArray()));
            if (extraTicket) proofBody.Write(Tlv(0x18, "unused-synthetic-ticket"u8.ToArray()));
            var content = proofBody.ToArray(); var db = new byte[44 + content.Length];
            db[0] = 2; BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(1), checked((ushort)db.Length));
            BinaryPrimitives.WriteUInt16BigEndian(db.AsSpan(3), 0x12); content.CopyTo(db,43); db[^1] = 3;
            var proofPlain = new byte[5+db.Length];
            BinaryPrimitives.WriteUInt16BigEndian(proofPlain.AsSpan(2), checked((ushort)db.Length)); db.CopyTo(proofPlain,5);
            var proofPacket = Frame(1,0,0,TeaProvider.Encrypt(proofPlain,shared));
            var proofResult = ((ValueTask<ProtocolEvent>)extendedParse.Invoke(new TransEmpService(), [new ReadOnlyMemory<byte>(proofPacket),bot])!).GetAwaiter().GetResult();
            if (proofResult is not TransEmp12EventResp proof || proof.Uin != 12345678
                || !proof.UnusualProof!.AsSpan().SequenceEqual("synthetic-device-proof"u8))
                throw new Exception("Reference device confirmation proof mismatch");
            Add(extraTicket ? "response_device_proof_extra_plain" : "response_device_proof_plain",proofPlain);
        }
        Console.WriteLine("PASS reference device QR proof parser with optional ordinary ticket");
        Console.WriteLine("PASS reference QR tag8 varint extension, absent DevInfo/GenInfo (redacted shape reconstruction)");
        Console.WriteLine("PASS reference response parsers: shared/random/ECDH compressed+uncompressed and Mac QR metadata without Linux TLV1c");
    }
}
