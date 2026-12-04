using System.Buffers.Binary;
using System.Numerics;

namespace Lagrange.Core.Common;

internal static class TongMacSignature
{
    // Envelope validation only. The SDK owns signature generation and token authentication.
    internal static void Validate(ReadOnlySpan<byte> sign, int expectedLength)
    {
        if (sign.Length != expectedLength) throw new InvalidDataException("TONG_MAC_SIGNATURE_LENGTH");
        if (expectedLength == 28)
        {
            Span<byte> first = stackalloc byte[28];
            new byte[] { 0xd4, 0xcc, 0x7a, 0x3d }.CopyTo(first);
            sign[..24].CopyTo(first[4..]);
            Span<byte> second = stackalloc byte[8];
            new byte[] { 0xbe, 0xa6, 0x10, 0x57 }.CopyTo(second);
            BinaryPrimitives.WriteUInt32LittleEndian(second[4..], XxHash(first, 0));
            if (sign[12] != sign[0] || BinaryPrimitives.ReadUInt32LittleEndian(sign[24..]) != XxHash(second, 0x279537a4))
                throw new InvalidDataException("TONG_MAC_SHORT_SIGNATURE_STRUCTURE");
        }
        else if (expectedLength == 96)
        {
            // Five encrypted 16-byte blocks + two modular-square footer words,
            // enclosed by the native center-out cumulative XOR.
            Span<byte> decoded = stackalloc byte[96];
            byte previous = 0;
            for (int left = 47; left >= 0; left--)
            {
                decoded[left] = (byte)(sign[left] ^ previous); previous = sign[left];
                int right = 95 - left;
                decoded[right] = (byte)(sign[right] ^ previous); previous = sign[right];
            }
            ulong a = BinaryPrimitives.ReadUInt64BigEndian(decoded[80..]);
            ulong b = BinaryPrimitives.ReadUInt64BigEndian(decoded[88..]);
            if (a == 0 || a >= 0x653595dc947fc1fd || b == 0 || b >= 0x74f3c7b3ac515ad9)
                throw new InvalidDataException("TONG_MAC_LONG_SIGNATURE_STRUCTURE");
        }
        else throw new InvalidDataException("TONG_MAC_SIGNATURE_MODE");
    }
    private static uint XxHash(ReadOnlySpan<byte> data, uint seed)
    {
        const uint p1 = 0x9e3779b1, p2 = 0x85ebca77, p3 = 0xc2b2ae3d, p4 = 0x27d4eb2f, p5 = 0x165667b1;
        unchecked
        {
            int cursor = 0; uint value;
            if (data.Length >= 16)
            {
                Span<uint> v = stackalloc uint[] { seed + p1 + p2, seed + p2, seed, seed - p1 };
                while (cursor + 16 <= data.Length)
                {
                    for (int i = 0; i < 4; i++) v[i] = BitOperations.RotateLeft(v[i] + BinaryPrimitives.ReadUInt32LittleEndian(data[(cursor + i * 4)..]) * p2, 13) * p1;
                    cursor += 16;
                }
                value = BitOperations.RotateLeft(v[0], 1) + BitOperations.RotateLeft(v[1], 7) + BitOperations.RotateLeft(v[2], 12) + BitOperations.RotateLeft(v[3], 18);
            }
            else value = seed + p5;
            value += (uint)data.Length;
            while (cursor + 4 <= data.Length)
            {
                value = BitOperations.RotateLeft(value + BinaryPrimitives.ReadUInt32LittleEndian(data[cursor..]) * p3, 17) * p4;
                cursor += 4;
            }
            while (cursor < data.Length) value = BitOperations.RotateLeft(value + data[cursor++] * p5, 11) * p1;
            value ^= value >> 15; value *= p2; value ^= value >> 13; value *= p3; return value ^ (value >> 16);
        }
    }
}
