using System.Collections.Frozen;
using Lagrange.Core.Common.Entity;
using Lagrange.Core.Events;
using Lagrange.Core.Exceptions;
using Lagrange.Core.Internal.Logic;

namespace Lagrange.Core.Internal.Context;

internal class EventContext : IDisposable
{
    private const string Tag = nameof(EventContext);

    private readonly BotContext _context;

    private readonly FrozenDictionary<Type, List<ILogic>> _events;

    private readonly FrozenDictionary<Type, ILogic> _logics;
    private readonly object _lifecycle = new();
    private bool _stopping;
    private int _active;
    private readonly TaskCompletionSource _drained = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private bool Enter()
    {
        lock (_lifecycle) { if (_stopping) return false; _active++; return true; }
    }
    private void Leave()
    {
        lock (_lifecycle) { if (--_active == 0 && _stopping) _drained.TrySetResult(); }
    }
    internal Task BeginQuiesce()
    {
        lock (_lifecycle) { _stopping = true; if (_active == 0) _drained.TrySetResult(); return _drained.Task; }
    }

    public EventContext(BotContext context)
    {
        _context = context;
        (_events, _logics) = EventLogicRegistry.Create(context);
    }

    public async ValueTask<T> SendEvent<T>(ProtocolEvent @event) where T : ProtocolEvent
    {
        if (!Enter()) throw new OperationCanceledException("QQ_RUNTIME_STOPPING");
        try { return await SendEventCore<T>(@event); }
        finally { Leave(); }
    }
    private async ValueTask<T> SendEventCore<T>(ProtocolEvent @event) where T : ProtocolEvent
    {
        try
        {
            await HandleOutgoingEvent(@event);
            var (frame, attribute) = await _context.ServiceContext.Resolve(@event);
            TongLoginBridge.Bind(_context, @event, frame);
            var @return = await _context.PacketContext.SendPacket(frame, attribute);
            ProtocolEvent resolved;
            try
            {
                resolved = await _context.ServiceContext.Resolve(@return);
                await TongLoginBridge.CompleteAsync(_context, frame, resolved);
            }
            catch
            {
                if (_context.Config.SignProvider is Lagrange.Core.Common.TongSignProvider tong) await tong.TimedOutAsync(frame);
                throw;
            }

            var result = resolved as T ?? throw new LagrangeException($"The event type is not the same as the expected type. Expected: {typeof(T)}, Actual: {resolved.GetType()}");
            await HandleIncomingEvent(result);
            return result;
        }
        catch (Exception e) when (e is not LagrangeException)
        {
            throw new LagrangeException("An error occurred while sending the event", e);
        }
    }

    private async ValueTask HandleIncomingEvent(ProtocolEvent @event)
    {
        if (_events.TryGetValue(@event.GetType(), out var logics))
        {
            foreach (var logic in logics)
            {
                try
                {
                    await logic.Incoming(@event);
                }
                catch (Exception e) when (e is not LagrangeException)
                {
                    throw new LagrangeException("An error occurred while processing the incoming event", e);
                }
            }
        }
    }

    private async ValueTask HandleOutgoingEvent(ProtocolEvent @event)
    {
        if (_events.TryGetValue(@event.GetType(), out var logics))
        {
            foreach (var logic in logics)
            {
                try
                {
                    await logic.Outgoing(@event);
                }
                catch (Exception e) when (e is not LagrangeException)
                {
                    throw new LagrangeException("An error occurred while processing the outgoing event", e);
                }
            }
        }
    }

    public async ValueTask HandleOutgoingEvent(EventBase @event)
    {
        if (_events.TryGetValue(@event.GetType(), out var logics))
        {
            foreach (var logic in logics)
            {
                try
                {
                    await logic.Outgoing(@event);
                }
                catch (Exception e) when (e is not LagrangeException)
                {
                    throw new LagrangeException("An error occurred while processing the outgoing event", e);
                }
            }
        }
    }

    public async Task HandleServerPacket(BotSsoPacket packet)
    {
        if (!Enter()) return;
        try
        {
            var @event = await _context.ServiceContext.Resolve(packet);
            await HandleIncomingEvent(@event);
        }
        catch (ServiceNotFoundException e)
        {
            _context.LogDebug(Tag, "Service not found for command: {0}", e.Command);
        }
        catch (Exception e)
        {
            _context.LogError(Tag, "Handle {0} server packet failed", e, packet.Command);
        }
        finally { Leave(); }
    }

    public T GetLogic<T>() where T : ILogic => (T)_logics[typeof(T)];

    public void Dispose()
    {
        foreach (var logic in _logics.Values)
        {
            if (logic is IDisposable disposable) disposable.Dispose();
        }
    }
}
